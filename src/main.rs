#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, ScrollArea, Vec2};
use lopdf::{dictionary, Document, Object, ObjectId};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([980.0, 620.0])
            .with_min_inner_size([720.0, 440.0])
            .with_title("PDF Splitter — Нарезка PDF на части"),
        ..Default::default()
    };

    eframe::run_native(
        "PDF Splitter",
        options,
        Box::new(|cc| {
            apply_modern_style(&cc.egui_ctx);
            Ok(Box::new(PdfSplitterApp::default()))
        }),
    )
}

fn apply_modern_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    let radius = CornerRadius::same(8);
    style.visuals.widgets.noninteractive.corner_radius = radius;
    style.visuals.widgets.inactive.corner_radius = radius;
    style.visuals.widgets.hovered.corner_radius = radius;
    style.visuals.widgets.active.corner_radius = radius;
    ctx.set_style(style);
}

enum ExportEvent {
    Progress(String),
    Finished(Result<Vec<PathBuf>, String>),
}

struct PdfSplitterApp {
    input_path: Option<PathBuf>,
    cached_doc: Option<Document>,
    page_count: usize,
    /// Номера страниц (от 2 до page_count), с которых начинается новый файл.
    split_starts: BTreeSet<usize>,
    /// Пользовательские диапазоны страниц (например: "30-40, 50-100").
    ranges_input: String,
    custom_ranges: Option<Vec<(usize, usize)>>,
    /// Шаг нарезки (каждые N страниц).
    chunk_size_input: String,
    /// Удалять ли неиспользуемые объекты (медленнее, но меньше размер файлов).
    prune_unused_objects: bool,
    status_message: Option<(String, bool)>,
    last_created_files: Vec<PathBuf>,
    export_rx: Option<Receiver<ExportEvent>>,
}

impl Default for PdfSplitterApp {
    fn default() -> Self {
        Self {
            input_path: None,
            cached_doc: None,
            page_count: 0,
            split_starts: BTreeSet::new(),
            ranges_input: String::new(),
            custom_ranges: None,
            chunk_size_input: "15".to_string(),
            prune_unused_objects: false,
            status_message: None,
            last_created_files: Vec::new(),
            export_rx: None,
        }
    }
}

fn parse_page_ranges(input: &str, max_page: usize) -> Result<Vec<(usize, usize)>, String> {
    if max_page == 0 {
        return Err("Сначала откройте PDF-файл.".to_string());
    }

    let mut ranges = Vec::new();
    for raw_part in input.split([',', ';']) {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }

        let (start, end) = if let Some((a, b)) = part.split_once("..").or_else(|| part.split_once('-')) {
            let a = a.trim().trim_start_matches('.');
            let b = b.trim().trim_start_matches('.');
            let start: usize = a
                .parse()
                .map_err(|_| format!("Некорректный диапазон: \"{part}\""))?;
            let end: usize = b
                .parse()
                .map_err(|_| format!("Некорректный диапазон: \"{part}\""))?;
            if start <= end {
                (start, end)
            } else {
                (end, start)
            }
        } else {
            let p: usize = part
                .parse()
                .map_err(|_| format!("Некорректный номер страницы: \"{part}\""))?;
            (p, p)
        };

        if start == 0 || end > max_page {
            return Err(format!(
                "Диапазон {start}-{end} выходит за пределы документа (1..={max_page})."
            ));
        }

        ranges.push((start, end));
    }

    if ranges.is_empty() {
        return Err("Введите хотя бы один диапазон, например: 30-40, 50-100".to_string());
    }

    Ok(ranges)
}

impl PdfSplitterApp {
    fn is_exporting(&self) -> bool {
        self.export_rx.is_some()
    }

    fn load_pdf(&mut self, path: PathBuf) {
        if self.is_exporting() {
            return;
        }
        match Document::load(&path) {
            Ok(doc) => {
                let count = doc.get_pages().len();
                self.input_path = Some(path);
                self.page_count = count;
                self.split_starts.clear();
                self.custom_ranges = None;
                self.last_created_files.clear();
                if count == 0 {
                    self.cached_doc = None;
                    self.status_message = Some(("В PDF не найдено страниц.".to_string(), true));
                } else {
                    self.cached_doc = Some(doc);
                    self.status_message = Some((
                        format!(
                            "Загружено страниц: {}. Введите диапазоны (30-40, 50-100) или шаг.",
                            count
                        ),
                        false,
                    ));
                }
            }
            Err(err) => {
                self.cached_doc = None;
                self.page_count = 0;
                self.custom_ranges = None;
                self.status_message = Some((format!("Ошибка чтения PDF: {}", err), true));
            }
        }
    }

    fn apply_custom_ranges(&mut self) {
        match parse_page_ranges(&self.ranges_input, self.page_count) {
            Ok(ranges) => {
                self.split_starts.clear();
                self.last_created_files.clear();
                let count = ranges.len();
                self.custom_ranges = Some(ranges);
                self.status_message = Some((
                    format!("Применено диапазонов: {count} (каждый сохранится отдельным PDF)."),
                    false,
                ));
            }
            Err(err) => {
                self.status_message = Some((err, true));
            }
        }
    }

    fn apply_fixed_step(&mut self) {
        if self.page_count <= 1 {
            return;
        }
        let Ok(step) = self.chunk_size_input.trim().parse::<usize>() else {
            self.status_message = Some((
                "Введите корректное целое число страниц (например, 15).".to_string(),
                true,
            ));
            return;
        };
        if step == 0 {
            self.status_message = Some((
                "Число страниц в части должно быть больше 0.".to_string(),
                true,
            ));
            return;
        }

        self.custom_ranges = None;
        self.split_starts.clear();
        self.last_created_files.clear();

        let mut next_start = 1 + step;
        while next_start <= self.page_count {
            self.split_starts.insert(next_start);
            next_start = next_start.saturating_add(step);
        }

        let parts_count = self.compute_ranges().len();
        self.status_message = Some((
            format!(
                "Размечено каждые {} стр. — получится частей: {}.",
                step, parts_count
            ),
            false,
        ));
    }

    /// Возвращает диапазоны страниц (1-based, включительно) для каждого итогового файла.
    fn compute_ranges(&self) -> Vec<(usize, usize)> {
        if let Some(ref ranges) = self.custom_ranges {
            return ranges.clone();
        }
        if self.page_count == 0 {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut start = 1usize;

        for &split_page in &self.split_starts {
            if split_page > start && split_page <= self.page_count {
                ranges.push((start, split_page - 1));
                start = split_page;
            }
        }

        if start <= self.page_count {
            ranges.push((start, self.page_count));
        }

        ranges
    }

    fn start_export(&mut self) {
        if self.is_exporting() {
            return;
        }
        let (Some(input_path), Some(source_doc)) =
            (self.input_path.clone(), self.cached_doc.clone())
        else {
            return;
        };
        let ranges = self.compute_ranges();
        let min_parts = if self.custom_ranges.is_some() { 1 } else { 2 };
        if ranges.len() < min_parts {
            self.status_message = Some((
                "Введите диапазоны (например, 30-40, 50-100), задайте шаг или отметьте страницы."
                    .to_string(),
                true,
            ));
            return;
        }

        let Some(out_dir) = rfd::FileDialog::new()
            .set_title("Выберите папку для сохранения частей PDF")
            .pick_folder()
        else {
            return;
        };

        let stem = input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let prune = self.prune_unused_objects;

        let (tx, rx) = mpsc::channel();
        self.export_rx = Some(rx);
        self.status_message = Some(("Подготовка к разбивке...".to_string(), false));

        thread::Builder::new()
            .name("pdf-export".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let res = export_ranges_parallel(&source_doc, &out_dir, &stem, &ranges, prune, &tx);
                let _ = tx.send(ExportEvent::Finished(res));
            })
            .ok();
    }

    fn poll_export_events(&mut self, ctx: &egui::Context) {
        let mut finished_result: Option<Result<Vec<PathBuf>, String>> = None;

        if let Some(rx) = &self.export_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    ExportEvent::Progress(msg) => {
                        self.status_message = Some((msg, false));
                    }
                    ExportEvent::Finished(res) => {
                        finished_result = Some(res);
                    }
                }
            }
        }

        if let Some(res) = finished_result {
            self.export_rx = None;
            match res {
                Ok(created) => {
                    let count_created = created.len();
                    self.last_created_files = created;
                    self.status_message = Some((
                        format!("Готово! Создано файлов: {}.", count_created),
                        false,
                    ));
                }
                Err(err) => {
                    self.status_message = Some((format!("Ошибка при сохранении: {}", err), true));
                }
            }
        }

        if self.is_exporting() {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for PdfSplitterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_export_events(ctx);
        let busy = self.is_exporting();

        if !busy {
            ctx.input(|i| {
                if !i.raw.dropped_files.is_empty() {
                    if let Some(file) = i.raw.dropped_files.first() {
                        if let Some(path) = &file.path {
                            if path
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|e| e.eq_ignore_ascii_case("pdf"))
                                .unwrap_or(false)
                            {
                                self.load_pdf(path.clone());
                            }
                        }
                    }
                }
            });
        }

        // Верхняя панель управления
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(RichText::new("PDF Splitter").strong());
                ui.separator();

                if ui
                    .add_enabled(!busy, egui::Button::new("📂 Открыть PDF"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("PDF документы", &["pdf"])
                        .pick_file()
                    {
                        self.load_pdf(path);
                    }
                }

                if self.page_count > 0 {
                    ui.separator();
                    ui.label("Диапазоны:");
                    let ranges_resp = ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.ranges_input)
                            .hint_text("30-40, 50-100")
                            .desired_width(145.0),
                    );
                    let apply_ranges = ui
                        .add_enabled(!busy, egui::Button::new("Взять диапазоны"))
                        .clicked();
                    if apply_ranges
                        || (ranges_resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        self.apply_custom_ranges();
                    }
                }

                if self.page_count > 1 {
                    ui.separator();
                    ui.label("Каждые:");
                    let input_resp = ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut self.chunk_size_input).desired_width(44.0),
                    );
                    ui.label("стр.");

                    let apply_clicked = ui
                        .add_enabled(!busy, egui::Button::new("Применить шаг"))
                        .clicked();
                    if apply_clicked
                        || (input_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        self.apply_fixed_step();
                    }
                }

                if !busy
                    && (!self.split_starts.is_empty() || self.custom_ranges.is_some())
                    && ui.button("✖ Сбросить").clicked()
                {
                    self.split_starts.clear();
                    self.custom_ranges = None;
                    self.last_created_files.clear();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dark = ui.ctx().style().visuals.dark_mode;
                    let icon = if dark { "☀ Светлая" } else { "🌙 Тёмная" };
                    if ui.button(icon).clicked() {
                        let next_visuals = if dark {
                            egui::Visuals::light()
                        } else {
                            egui::Visuals::dark()
                        };
                        ctx.set_visuals(next_visuals);
                    }
                });
            });
            ui.add_space(6.0);
        });

        // Нижняя панель статуса и кнопки экспорта
        egui::TopBottomPanel::bottom("bottom_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if let Some((msg, is_err)) = &self.status_message {
                    let color = if *is_err {
                        Color32::from_rgb(220, 80, 80)
                    } else {
                        Color32::from_rgb(70, 175, 110)
                    };
                    ui.colored_label(color, msg);
                } else {
                    ui.label("Перетащите PDF-файл сюда или нажмите «Открыть PDF».");
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ranges = self.compute_ranges();
                    let min_parts = if self.custom_ranges.is_some() { 1 } else { 2 };
                    let can_split = !busy && ranges.len() >= min_parts;
                    let btn_text = if busy {
                        "⏳ Обработка...".to_string()
                    } else if can_split {
                        format!("✂ Сохранить {} PDF", ranges.len())
                    } else {
                        "✂ Разбить PDF".to_string()
                    };

                    if ui
                        .add_enabled(can_split, egui::Button::new(RichText::new(btn_text).strong()))
                        .clicked()
                    {
                        self.start_export();
                    }

                    ui.add_enabled(
                        !busy,
                        egui::Checkbox::new(&mut self.prune_unused_objects, "Чистить объекты"),
                    )
                    .on_hover_text(
                        "Уменьшает размер файлов, но заметно замедляет обработку больших PDF",
                    );
                });
            });
            ui.add_space(6.0);
        });

        // Основной контент
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.page_count == 0 {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Выберите или перетащите PDF-файл")
                                .size(18.0)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            "Введите диапазоны (30-40, 50-100), шаг страниц или отметьте страницы вручную.",
                        );
                    });
                });
                return;
            }

            if let Some(path) = &self.input_path {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Файл:").strong());
                    ui.label(path.display().to_string());
                    ui.label(format!("({} стр.)", self.page_count));
                });
                ui.add_space(6.0);
            }

            ui.columns(2, |columns| {
                // Левая колонка: список страниц
                columns[0].group(|ui| {
                    ui.heading("Страницы документа");
                    ui.label(
                        RichText::new(
                            "Поставьте галочку на странице, с которой начнётся новый файл:",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);

                    let row_height = 24.0;
                    ScrollArea::vertical()
                        .id_salt("pages_scroll")
                        .show_rows(ui, row_height, self.page_count, |ui, row_range| {
                            for idx in row_range {
                                let p = idx + 1;
                                ui.set_min_height(row_height);
                                if p == 1 {
                                    ui.horizontal(|ui| {
                                        ui.add_enabled(false, egui::Checkbox::new(&mut false, ""));
                                        ui.label("Стр. 1 (всегда начало 1-го файла)");
                                    });
                                } else {
                                    let was_cut = self.custom_ranges.is_none()
                                        && self.split_starts.contains(&p);
                                    let label = if was_cut {
                                        format!("Стр. {}  —  ✂ новый файл отсюда", p)
                                    } else {
                                        format!("Стр. {}", p)
                                    };
                                    let mut is_cut = was_cut;
                                    let resp = ui.add_enabled(
                                        !busy,
                                        egui::Checkbox::new(&mut is_cut, label),
                                    );
                                    if resp.changed() {
                                        self.custom_ranges = None;
                                        if is_cut {
                                            self.split_starts.insert(p);
                                        } else {
                                            self.split_starts.remove(&p);
                                        }
                                        self.last_created_files.clear();
                                    }
                                }
                            }
                        });
                });

                // Правая колонка: превью частей
                columns[1].group(|ui| {
                    let ranges = self.compute_ranges();
                    ui.heading(format!("Итоговые файлы ({})", ranges.len()));
                    ui.label(
                        RichText::new("Каждый блок сохранится как отдельный PDF:")
                            .small()
                            .weak(),
                    );
                    ui.add_space(4.0);

                    ScrollArea::vertical().id_salt("parts_scroll").show(ui, |ui| {
                        for (i, (start_p, end_p)) in ranges.iter().enumerate() {
                            let pages_in_part = end_p - start_p + 1;
                            egui::Frame::new()
                                .fill(ui.visuals().faint_bg_color)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("Часть {}", i + 1))
                                                .strong()
                                                .size(15.0),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(format!("{} стр.", pages_in_part));
                                            },
                                        );
                                    });
                                    ui.label(format!("Страницы с {} по {}", start_p, end_p));
                                });
                            ui.add_space(6.0);
                        }

                        if !self.last_created_files.is_empty() {
                            ui.separator();
                            ui.label(RichText::new("Сохранённые файлы:").strong());
                            for f in &self.last_created_files {
                                if let Some(name) = f.file_name().and_then(|n| n.to_str()) {
                                    ui.monospace(name);
                                }
                            }
                        }
                    });
                });
            });
        });
    }
}

fn export_ranges_parallel(
    source_doc: &Document,
    out_dir: &PathBuf,
    stem: &str,
    ranges: &[(usize, usize)],
    prune_unused_objects: bool,
    tx: &Sender<ExportEvent>,
) -> Result<Vec<PathBuf>, String> {
    let pages_map = source_doc.get_pages();
    let total = ranges.len();
    let completed = AtomicUsize::new(0);

    let _ = tx.send(ExportEvent::Progress(format!(
        "Параллельное сохранение 0/{}...",
        total
    )));

    let results: Vec<Result<PathBuf, String>> = ranges
        .par_iter()
        .enumerate()
        .map(|(idx, &(start_p, end_p))| {
            let out_name = format!("{stem}_part_{:02}_p{start_p}-{end_p}.pdf", idx + 1);
            let out_path = out_dir.join(out_name);

            extract_range_from_cloned_doc(
                source_doc,
                &pages_map,
                &out_path,
                start_p,
                end_p,
                prune_unused_objects,
            )?;

            let done_now = completed.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = tx.send(ExportEvent::Progress(format!(
                "Сохранено частей: {}/{}...",
                done_now, total
            )));

            Ok(out_path)
        })
        .collect();

    let mut created = Vec::with_capacity(total);
    for res in results {
        created.push(res?);
    }

    Ok(created)
}

fn extract_range_from_cloned_doc(
    source_doc: &Document,
    pages_map: &BTreeMap<u32, ObjectId>,
    output_path: &PathBuf,
    start_page: usize,
    end_page: usize,
    prune_unused_objects: bool,
) -> Result<(), String> {
    let mut target_page_ids: Vec<ObjectId> =
        Vec::with_capacity(end_page.saturating_sub(start_page) + 1);
    for p in start_page..=end_page {
        if let Some(&obj_id) = pages_map.get(&(p as u32)) {
            target_page_ids.push(obj_id);
        }
    }

    if target_page_ids.is_empty() {
        return Err("Диапазон страниц пуст".to_string());
    }

    let mut doc = source_doc.clone();
    let target_set: HashSet<ObjectId> = target_page_ids.iter().copied().collect();

    for (&_p_num, &obj_id) in pages_map.iter() {
        if !target_set.contains(&obj_id) {
            doc.delete_object(obj_id);
        }
    }

    let pages_root_id = doc
        .catalog()
        .and_then(|cat| cat.get(b"Pages"))
        .and_then(|obj| obj.as_reference())
        .map_err(|e| e.to_string())?;

    let mut kids_refs: Vec<Object> = Vec::with_capacity(target_page_ids.len());
    for page_id in &target_page_ids {
        if let Ok(page_dict) = doc.get_object_mut(*page_id).and_then(|o| o.as_dict_mut()) {
            page_dict.set("Parent", Object::Reference(pages_root_id));
        }
        kids_refs.push(Object::Reference(*page_id));
    }

    if let Ok(pages_dict) = doc.get_object_mut(pages_root_id).and_then(|o| o.as_dict_mut()) {
        pages_dict.set("Kids", Object::Array(kids_refs));
        pages_dict.set("Count", Object::Integer(target_page_ids.len() as i64));
    }

    if prune_unused_objects {
        doc.prune_objects();
    }

    if doc.get_object(pages_root_id).is_err() {
        let new_pages_id = doc.add_object(dictionary! {
            "Type" => "Pages",
            "Kids" => target_page_ids.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>(),
            "Count" => target_page_ids.len() as i64,
        });
        if let Ok(catalog) = doc.catalog_mut() {
            catalog.set("Pages", Object::Reference(new_pages_id));
        }
    }

    doc.save(output_path).map_err(|e| e.to_string())?;
    Ok(())
}
