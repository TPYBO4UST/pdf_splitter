use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, ScrollArea, Vec2};
use lopdf::{dictionary, Document, Object, ObjectId};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([860.0, 580.0])
            .with_min_inner_size([640.0, 420.0])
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

#[derive(Default)]
struct PdfSplitterApp {
    input_path: Option<PathBuf>,
    page_count: usize,
    /// Номера страниц (от 2 до page_count), с которых начинается новый файл.
    split_starts: BTreeSet<usize>,
    status_message: Option<(String, bool)>, // (текст, is_error)
    last_created_files: Vec<PathBuf>,
}

impl PdfSplitterApp {
    fn load_pdf(&mut self, path: PathBuf) {
        match Document::load(&path) {
            Ok(doc) => {
                let pages = doc.get_pages();
                let count = pages.len();
                self.input_path = Some(path);
                self.page_count = count;
                self.split_starts.clear();
                self.last_created_files.clear();
                if count == 0 {
                    self.status_message = Some(("В PDF не найдено страниц.".to_string(), true));
                } else {
                    self.status_message = Some((
                        format!(
                            "Загружено страниц: {}. Выберите страницы начала новых частей.",
                            count
                        ),
                        false,
                    ));
                }
            }
            Err(err) => {
                self.status_message = Some((format!("Ошибка чтения PDF: {}", err), true));
            }
        }
    }

    /// Возвращает диапазоны страниц (1-based, включительно) для каждого итогового файла.
    fn compute_ranges(&self) -> Vec<(usize, usize)> {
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

    fn export_parts(&mut self) {
        let Some(input_path) = self.input_path.clone() else {
            return;
        };
        let ranges = self.compute_ranges();
        if ranges.len() < 2 {
            self.status_message = Some((
                "Выберите хотя бы одну страницу (начиная со 2-й), чтобы разбить файл.".to_string(),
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
            .unwrap_or("document");

        let mut created = Vec::with_capacity(ranges.len());

        for (idx, (start_p, end_p)) in ranges.into_iter().enumerate() {
            let out_name = format!("{stem}_part_{:02}_p{start_p}-{end_p}.pdf", idx + 1);
            let out_path = out_dir.join(out_name);

            if let Err(err) = extract_page_range(&input_path, &out_path, start_p, end_p) {
                self.status_message = Some((
                    format!("Ошибка при сохранении части {}: {}", idx + 1, err),
                    true,
                ));
                return;
            }
            created.push(out_path);
        }

        let count_created = created.len();
        self.last_created_files = created;
        self.status_message = Some((
            format!(
                "Готово! Создано файлов: {} в папке {}",
                count_created,
                out_dir.display()
            ),
            false,
        ));
    }
}

impl eframe::App for PdfSplitterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Поддержка drag-and-drop PDF прямо в окно приложения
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

        // Верхняя панель управления
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(RichText::new("PDF Splitter").strong());
                ui.separator();

                if ui.button("📂 Открыть PDF").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("PDF документы", &["pdf"])
                        .pick_file()
                    {
                        self.load_pdf(path);
                    }
                }

                if !self.split_starts.is_empty() && ui.button("✖ Сбросить разрезы").clicked() {
                    self.split_starts.clear();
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
                    let can_split = ranges.len() >= 2;
                    let btn_text = if can_split {
                        format!("✂ Разбить на {} PDF", ranges.len())
                    } else {
                        "✂ Разбить PDF".to_string()
                    };

                    if ui
                        .add_enabled(can_split, egui::Button::new(RichText::new(btn_text).strong()))
                        .clicked()
                    {
                        self.export_parts();
                    }
                });
            });
            ui.add_space(6.0);
        });

        // Основной контент: слева страницы, справа итоговые файлы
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
                        ui.label("Отмечайте страницы, с которых должен начинаться новый документ.");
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

                    ScrollArea::vertical().id_salt("pages_scroll").show(ui, |ui| {
                        for p in 1..=self.page_count {
                            if p == 1 {
                                ui.horizontal(|ui| {
                                    ui.add_enabled(false, egui::Checkbox::new(&mut false, ""));
                                    ui.label("Стр. 1 (всегда начало 1-го файла)");
                                });
                            } else {
                                let was_cut = self.split_starts.contains(&p);
                                let label = if was_cut {
                                    format!("Стр. {}  —  ✂ новый файл отсюда", p)
                                } else {
                                    format!("Стр. {}", p)
                                };
                                let mut is_cut = was_cut;
                                let resp = ui.checkbox(&mut is_cut, label);
                                if resp.changed() {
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

/// Извлекает диапазон страниц [start_page..=end_page] (1-based) в отдельный PDF-файл.
fn extract_page_range(
    source_path: &PathBuf,
    output_path: &PathBuf,
    start_page: usize,
    end_page: usize,
) -> Result<(), String> {
    let mut doc = Document::load(source_path).map_err(|e| e.to_string())?;
    let pages_map = doc.get_pages(); // BTreeMap<u32, ObjectId>

    let mut target_page_ids: Vec<ObjectId> = Vec::new();
    for p in start_page..=end_page {
        let p_u32 = p as u32;
        if let Some(&obj_id) = pages_map.get(&p_u32) {
            target_page_ids.push(obj_id);
        }
    }

    if target_page_ids.is_empty() {
        return Err("Диапазон страниц пуст".to_string());
    }

    let target_set: std::collections::HashSet<ObjectId> = target_page_ids.iter().copied().collect();

    // Удаляем все страницы, не входящие в целевой диапазон
    for (&_p_num, &obj_id) in pages_map.iter() {
        if !target_set.contains(&obj_id) {
            doc.delete_object(obj_id);
        }
    }

    // Собираем новый Pages tree с сохранением порядка страниц в диапазоне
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

    // Очищаем неиспользуемые объекты
    doc.prune_objects();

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
