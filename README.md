<p align="center">
  <img src="assets/banner.png" alt="PDF Splitter" width="100%" />
</p>

<h1 align="center">pdf_splitter</h1>

<p align="center">
  <strong>Быстрый GUI-сплиттер PDF на Rust (<code>egui</code> + <code>lopdf</code> + <code>rayon</code>)</strong><br/>
  Нарезка по диапазонам, фиксированному шагу и точкам разрыва — без зависания UI
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/TPYBO4UST/pdf_splitter?style=for-the-badge&label=release" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Rust-egui%20%2B%20lopdf-DEA584?style=for-the-badge&logo=rust&logoColor=black" alt="Rust" />
  <img src="https://img.shields.io/badge/Windows-.exe%20ready-0078D6?style=for-the-badge&logo=windows&logoColor=white" alt="Windows" />
  <img src="https://img.shields.io/badge/macOS-supported-000000?style=for-the-badge&logo=apple&logoColor=white" alt="macOS" />
</p>

---

### Зачем это нужно
Обычные онлайн-сервисы режут PDF медленно, ограничивают размер и тянут файлы в облако. **pdf_splitter** работает локально, кэширует документ в памяти, распараллеливает экспорт частей через `rayon` и не вешает окно на книгах 400+ страниц.

### Что умеет
* **Произвольные диапазоны:** `30-40, 50-100` или одиночные страницы вроде `12, 30-40, 50-100` — каждый отрезок уходит в отдельный PDF.
* **Фиксированный шаг:** «каждые N страниц» (по умолчанию `15`) с авторазметкой и ручной доводкой.
* **Визуальный выбор разрывов:** ленивый список страниц (`show_rows`) + drag-and-drop PDF в окно.
* **Параллельный экспорт + живой статус:** фоновый поток и счётчик `X/Y`, окно не уходит в «Не отвечает».
* **Контроль размера vs скорости:** очистка неиспользуемых объектов (`prune_objects`) вынесена в опцию — по умолчанию выключена для максимальной скорости.
* **Windows-сборка без лишней консоли:** `windows_subsystem = "windows"` и вшитая иконка `assets/icon.ico` через `build.rs` + `winres`.

---

### Скачать
Готовый бинарник для Windows лежит во вкладке **[Releases](../../releases)** — скачайте `pdf_splitter.exe` и запускайте без установки.

### Сборка из исходников
```bash
git clone [https://github.com/TPYBO4UST/pdf_splitter.git](https://github.com/TPYBO4UST/pdf_splitter.git)
cd pdf_splitter
cargo run --release
