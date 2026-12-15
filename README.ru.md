# Readbait

[English](README.md) | **Русский**

Readbait превращает папку текстов (философия, нон-фикшн, статьи, научные работы, исходный код) в ленту карточек, похожую на соцсеть: листаешь, как короткие посты, только вместо постов куски книг.

Всё написано на Rust и работает локально: на компьютере (Linux, окно на egui) и на Android (APK). Сети приложение не использует, за читателем не следит. Проект некоммерческий.

## Что умеет

- **Конвертация** PDF, DjVu, EPUB, FB2, DOCX, HTML, TXT/MD и исходников в `text.md` + картинки. Для PDF и DjVu каждая страница проверяется отдельно: текстовый слой, плохой слой или скан.
- **OCR сканов** (PP-OCRv5 mobile через `rten`, русский и английский). Распознаются только страницы, где нужен OCR; работает в фоне, с очередью и продолжением после перерыва.
- **Резчик** режет текст на карточки по 400–1200 символов (цель около 700), по границам абзацев и предложений. Размер меняется ползунком в ⚙.
- **Классификация и фильтр**: у карточек есть метки (мусор, оглавление и т. п.), фильтр в ⚙ скрывает их, ничего не удаляя.
- **Порядок ленты** задают моды `.so` с C-интерфейсом: «По порядку», «Рандом» и другие.
- **Модули интерфейса**: словарь по тапу на слово (Wiktionary и WordNet), сжатие текста двойным тапом, закладки, заметки и выделения, «Скрытое», «Слово дня», библиотека с обложками.
- **Язык интерфейса**: русский и английский (переключается на лету в ⚙).
- **Геймификация**: прочитанные байты начисляются как валюта, за неё долгим нажатием покупается карточка в коллекцию (с редкостью и «созвездием» понятий).

## Структура репозитория

| Папка | Что там |
|---|---|
| `feed_app/` | Приложение: workspace из `app` (окно и Android), `rb_cards` (резчик, метки), `rb_mod` (общие типы для модов), `squeeze` (сжатие). |
| `feed_app/mods/` | Моды: `order/*` (порядок ленты), `compress/natasha` (сжатие), `topic` (программа `rb_topic` для «Слова дня»). |
| `feed_app/android/` | Сборка APK без Android Studio: `build.sh`, манифест, Java-обёртка. |
| `convert_bench/rust/` | Конвертер `rb-convert` (форматы, разметка страниц, OCR). |
| `cards_proto/` | Утилиты резчика из командной строки: `cards_proto`, `feed_data`, `rb-classify`. |
| `ocr/models/` | Модели OCR (в git не входят, см. ниже). |
| `android/env.sh` | Пути к Android SDK, NDK и JDK. |

## Сборка и запуск на компьютере (Linux)

Нужен Rust 1.85+ (edition 2024). Для сжатия на Python-запасном пути нужен `python3`.

### 1. Сторонние файлы (не в git)

- **PDFium** для PDF: готовая сборка (например, [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)), распаковать в `convert_bench/third_party/pdfium/` так, чтобы был `convert_bench/third_party/pdfium/lib/libpdfium.so`. Другое место можно указать через `PDFIUM_DIR`.
- **Модели OCR** в `ocr/models/` (или в папку из `RB_OCR_MODELS`):
  - `det.onnx`: [PP-OCRv5_mobile_det_infer.onnx](https://huggingface.co/tamnvcc/PaddleOCRv5/resolve/main/PP-OCRv5_mobile_det_infer.onnx), переименовать в `det.onnx`;
  - `rec.onnx` и `dict.txt`: [monkt/paddleocr-onnx, languages/eslav](https://huggingface.co/monkt/paddleocr-onnx/tree/main/languages/eslav).

  Без моделей всё работает, кроме OCR сканов.

### 2. Конвертер

```sh
cd convert_bench/rust
cargo build --release      # даёт target/release/rb-convert
```

Приложение ищет его именно там: без него книги из ⚙ не добавляются.

### 3. Приложение

```sh
cd feed_app
./run.sh
```

`run.sh` собирает моды порядка из `mods/order/*` в `mods/order/<имя>.so`, собирает `rb_topic`, один раз ставит `compress/.venv` (natasha + spaCy) и выгружает модели сжатия в `data/squeeze/`, затем запускает `cargo run --release -p readbait`. Если необязательная часть не собралась, лента работает без неё.

Мод сжатия на Rust `run.sh` не собирает. Его собирают вручную:

```sh
cd feed_app/mods/compress/natasha
cargo build --release
cp target/release/libnatasha.so ../natasha.so
```

Без него сжатие идёт через Python-скрипт `compress/squeeze.py`.

### Словарь (необязательно)

Всплывающий словарь читает `feed_app/data/dict/ru.bin` и `en.bin`, их собирает `rb-dict`:

```sh
cd feed_app
# русский: дамп Викисловаря с kaikki.org (ru-extract.jsonl.gz)
zcat ru-extract.jsonl.gz | cargo run --release --bin rb-dict ru - data/dict
# английский: распакованный WordNet 3.0
cargo run --release --bin rb-dict en path/to/WordNet-3.0/dict data/dict
```

### Тесты

```sh
cd feed_app && cargo test --release -p readbait
```

Часть тестов (`core_ui/ui_check.rs`, `render_test.rs`) читает настоящую библиотеку из `convert_bench/out/rust/auto` и без неё не пройдёт. Тесты тяжёлые: на слабой машине лучше запускать с `-j 2`.

## Сборка APK

```sh
source android/env.sh           # SDK, NDK, JDK в ~/Android (переменные можно переопределить)
feed_app/android/build.sh       # APK: feed_app/android/target/apk/readbait.apk
```

Кроме сборки для компьютера нужен PDFium для Android: `convert_bench/third_party/pdfium-android/lib/libpdfium.so` (arm64) и `pdfium-android-x64/` для эмулятора. Модели из `ocr/models/` кладутся в APK, если они есть.

Переменные `build.sh`: `ABIS` (`arm64-v8a` по умолчанию, `x86_64` для эмулятора), `KEYSTORE`, `OUT_APK`, `JOBS`, `SHIP_LIBRARY=1` (положить в APK библиотеку с компьютера; по умолчанию телефон стартует пустым, книги добавляются через системный выбор файлов). Без NDK скрипт собирает своим заменителем из `feed_app/android/ndk/` (список пакетов apt указан в начале `build.sh`).

**Ключ подписи.** Если `android/readbait.keystore` нет, `build.sh` создаёт его сам. Храните его: обновление, подписанное другим ключом, не встанет поверх установленного приложения. В git ключ не попадает (`*.keystore` в `.gitignore`).

## Как добавить источники

**Из приложения.** ⚙ → Библиотека → «+ Добавить», выбрать файлы. Каждый файл проходит через `rb-convert --engine auto` в папку источников, потом нарезается только новый источник. Одинаковые файлы и одинаковые тексты второй раз не добавляются. Сканы уходят в фоновую очередь OCR, полоса прогресса видна в ⚙. Убранный источник на компьютере переезжает в `removed_sources/` рядом с папкой источников, а не удаляется.

**Вручную.** Источник — это папка с `text.md`, `meta.json` и `images/`. Папка источников по умолчанию `convert_bench/out/rust/auto/`. Можно указать другую ключом `converted_dir` в `feed_app/data/settings.json` или первым аргументом `readbait <папка>`. Сконвертировать файлы пачкой:

```sh
convert_bench/rust/target/release/rb-convert batch convert_bench/out/rust/auto книги/*.pdf книги/*.epub
```

Скан отдельно: `rb-convert ocr [--pages 0..3] [--resume] скан.pdf папка_вывода` (все опции: `rb-convert ocr` без аргументов).

Нарезка карточек делается при загрузке и кешируется по каждому источнику (`source_feed.json` в его папке).

## Как писать моды и модули

Расширять можно двумя способами: моды подгружаются как `.so` и не требуют пересборки приложения, модули встроены в код.

### Мод порядка ленты (`mods/order/`)

Крейт типа `cdylib`, одна функция:

```rust
use rb_mod::{Card, Rng, export_order};

// cards: карточки после фильтра; вернуть перестановку индексов 0..cards.len()
fn order(cards: &[Card], seed: u32) -> Vec<usize> {
    let mut v: Vec<usize> = (0..cards.len()).collect();
    v.sort_by_key(|&i| (cards[i].pos, cards[i].src));
    v
}

export_order!("Название в настройках", order);
```

У `Card` есть поля `src`, `pos`, `kind` (0 проза, 1 диалог, 2 техн., 3 код), `entry` и `quality`. Для образца смотрите `mods/order/random`. Папку с `Cargo.toml` (зависимость `rb_mod = { path = "../../../rb_mod" }`) кладите в `feed_app/mods/order/<имя>/`: `run.sh` соберёт её в `mods/order/<имя>.so`, и мод появится в ⚙ → Лента. Готовый `.so` можно просто положить туда же. Мод может быть на любом языке, если экспортирует C-функции `rb_abi_version`, `rb_order_name` и `rb_order` (описаны в `feed_app/rb_mod/src/lib.rs`). Паника или неверный результат делают мод серым, приложение при этом не падает.

### Мод сжатия (`mods/compress/`)

C-интерфейс с JSON на входе и выходе: `rb_compress_init`, `rb_compress`, `rb_compress_free` и другие. Он описан в шапке `feed_app/mods/compress/natasha/src/lib.rs`. Приложение берёт первый `.so` из `mods/compress/`, который загрузился, с моделями из `data/squeeze/`.

### Мод классификации (`mods/classify/`)

Ставит карточкам метки и числовые признаки, сам ничего не скрывает. Интерфейс (`export_classify!`) описан в `feed_app/rb_mod/src/classify.rs`, запускает `rb-classify` из `cards_proto`. Готовых модов этого типа в репозитории пока нет.

### Модуль интерфейса (`feed_app/app/src/modules/`)

Модуль — одна функция приложения от начала до конца: свой триггер, состояние, отрисовка и свой кусок ⚙. Ядро (`core_ui/`) отвечает за ленту, ввод, ⚙ и тему, а модуль видит приложение только через `Cx`.

1. Создайте `modules/<имя>.rs` с типом, реализующим трейт `Module` (`core_ui/module.rs`). У всех методов пустая реализация по умолчанию, пишите только нужные: `event` (тап по слову, двойной тап, долгое нажатие, смена библиотеки), `keys`, `pointer`, `poll` (фоновая работа), `settings` для своего `Slot` в ⚙, `load`/`save` для своего ключа в `settings.json`, `card_text`, кнопки слева от ⚙.
2. Объявите в файле `pub(crate) const ORDER: u32 = …;` и `pub(crate) fn new() -> Box<dyn crate::core_ui::Module>`. `build.rs` автоматически находит такие файлы и подключает их в `modules/mod.rs` по возрастанию `ORDER`: первый модуль, ответивший `Flow::Eat`, забирает ввод. Если модуль не нужен на телефоне, поставьте `#[cfg(not(target_os = "android"))]` в начале файла.
3. Если модулю не хватает возможности, она добавляется в ядро в одном месте: новый вариант `Event`, метод `Cx`, метод `Module` с пустым умолчанием или новый `Slot`. Модули друг друга не видят, общие данные хранит ядро.

Примеры от простого к сложному: `hidden.rs`, `word.rs`, `marks.rs`, `ocr.rs`.

## Данные

Всё, что приложение пишет, лежит в `feed_app/data/` и в git не попадает: настройки, журнал чтения, заметки, начисленные байты (`earned.json`), коллекция, кеши, отчёты о падениях (`data/crash/`). Отчёты остаются на устройстве и никуда не отправляются.

## Лицензия

Код Readbait распространяется по лицензии MIT, см. [LICENSE](LICENSE).

Зависимости Rust выпущены под MIT, Apache-2.0, BSD, Zlib, ISC, Unicode-3.0, BSL-1.0 и MPL-2.0 (`cssparser` и `selectors` через `dom_smoothie`, используются без изменений). Все эти лицензии совместимы с MIT.

Конвертер может работать с движками `mupdf` (AGPL-3.0) и `html2md` (GPL-3.0). Они нужны только для сравнения и по умолчанию выключены. Если собрать с `--features mupdf,html2md`, весь бинарник подпадает под AGPL/GPL, поэтому такую сборку нельзя распространять под MIT.

Сторонние файлы в репозиторий не входят, но `build.sh` кладёт их в APK. У каждого своя лицензия, и при распространении APK её условия нужно соблюдать:

| Что | Лицензия | Условие |
|---|---|---|
| PDFium (`libpdfium.so`) | BSD-3-Clause, Apache-2.0 | сохранить тексты лицензий (они лежат в архиве pdfium-binaries) |
| Модели OCR (PaddleOCR PP-OCRv5) | Apache-2.0 | указать источник и лицензию |
| Словарь `ru.bin` (Викисловарь через kaikki.org) | CC BY-SA 4.0 | указать авторство (Wiktionary, kaikki.org); собранный словарь распространяется под той же лицензией |
| Словарь `en.bin` (Princeton WordNet 3.0) | WordNet License | сохранить уведомление об авторских правах Princeton |
| Модели сжатия (Natasha/Slovnet, spaCy `en_core_web_sm`) | MIT | указать авторство |

Шрифты приложение не встраивает, а берёт системные.
