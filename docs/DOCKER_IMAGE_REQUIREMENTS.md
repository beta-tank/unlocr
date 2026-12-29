# Требования к Docker image для разработки и проверки unlocr

Дата проверки: **15 ноября 2026 года**.

Документ описывает изменения **образа изолированного контейнера**, в котором
выполнялась работа. Dockerfile этого окружения в репозитории не найден: изменения
нужно внести в инфраструктуру, которая собирает и запускает этот image.

## 1. Обязательные изменения

| Компонент | Фактически в текущем контейнере | Что закрепить при сборке image |
| --- | --- | --- |
| Базовая ОС / glibc | Debian 13.7 (trixie), `libc6`/`libc6-dev` **2.41-12+deb13u4** | Для **текущего опубликованного Linux llama-server** — совместимую userspace-среду с **glibc ≥ 2.43** |
| Rust | `rustc 1.99.1`, target `x86_64-unknown-linux-gnu` | Минимум проекта **1.99**; воспроизводимый проверенный baseline — **1.99.1** |
| Cargo | **1.99.1** | Устанавливать вместе с выбранным Rust toolchain |
| Rust components | `rustfmt` и `clippy` установлены | Включить оба в image: они обязательны для workspace gates |
| Архитектура | Linux **x86_64** | Для имеющегося managed Linux engine использовать image `linux/amd64` |

**Rust в текущей сессии уже обновлён до подходящей версии.** Ранее упомянутая
необходимость обновления относится к окружениям с Rust ниже 1.99. При пересоздании
контейнера подходящий toolchain должен появляться из image, а не зависеть от ручной
установки в предыдущей сессии. Требование зафиксировано в
`Cargo.toml` → `[workspace.package].rust-version = "1.99"`; зависимость
`latex-rust = 3.0.3` также требует этот MSRV.

## 2. glibc: обновить базовый образ целиком

Реальная ошибка текущего pinned executable — отсутствие версии **`GLIBC_2.43`**
в `libm.so.6`. На glibc 2.41 его нативный `--version` завершается с кодом 1.
Это несовместимость runtime движка, а не ошибка Rust-компиляции приложения.
Подробности и SHA256 артефактов: [OCR2_LOCAL_ACCEPTANCE.md](OCR2_LOCAL_ACCEPTANCE.md).

При создании image:

1. Выбрать дистрибутивный base image, штатные репозитории которого предоставляют
   **glibc 2.43 или новее**. Проверять версию фактически собранного image; одного
   нового имени тега недостаточно.
2. Использовать согласованные пакеты runtime/loader/`libm` и development headers
   из этого дистрибутива, включая `libc6` и `libc6-dev` для Debian/Ubuntu-подобной базы.
3. Закрепить проверенный base image по **тегу и digest**, а обновления делать
   отдельным пересмотром версии образа.
4. Если образ многостадийный, проверить glibc **конечного stage**, в котором
   запускаются unlocr и llama-server. Новая glibc только в builder stage не исправит
   запуск в старом runtime stage.
5. Запустить именно закреплённый executable без дополнительного loader и без
   подмены `LD_LIBRARY_PATH`.

Обычное обновление пакетов внутри trixie не гарантирует переход на glibc 2.43:
нужен соответствующий базовый дистрибутив/release. Не переносить отдельные
`libc.so.6`, `libm.so.6` или loader из другого дистрибутива в системные каталоги
старого image. Изолированный loader из `/tmp/opencode/ocr2-runtime` использовался
только для эксперимента; он не является настройкой нового image.

Проверка в Dockerfile для Debian/Ubuntu-подобной базы:

```dockerfile
RUN libc_version="$(getconf GNU_LIBC_VERSION)" \
    && dpkg --compare-versions "${libc_version#glibc }" ge 2.43
```

glibc находится в userspace контейнера. Для устранения **этой** ошибки требуется
обновить image, а не glibc на Docker host. Совместимость с ядром хоста и GPU
проверяется отдельно.

### Граница требования glibc 2.43

Это требование **конкретного текущего Linux engine asset**, а не установленный
минимум glibc для всех сборок исходников unlocr. В проекте уже изменён workflow
движка: следующий asset должен собираться на более старом ABI baseline и проходить
native launch gates. После публикации новой immutable-сборки и обновления pins
требование контейнера нужно пересмотреть по её фактической совместимости.

Само обновление контейнера не исправляет совместимость опубликованного движка
с пользовательскими компьютерами на старой glibc и не закрывает stage 0.

## 3. Rust: фиксированная версия и установка для рабочего пользователя

Для image с уже установленным `rustup`:

```dockerfile
ARG RUST_TOOLCHAIN=1.99.1
RUN rustup toolchain install "${RUST_TOOLCHAIN}" --profile minimal \
      --component rustfmt --component clippy \
    && rustup default "${RUST_TOOLCHAIN}"
```

Если `rustup` устанавливается впервые, передать его installer те же
`--default-toolchain 1.99.1 --profile minimal --component rustfmt,clippy`.
Не полагаться на distro-пакет `rustc`, пока его версия не проверена, или на
изменяющийся канал `stable` без записи фактической версии.

Обеспечить корректные `PATH`, `CARGO_HOME`, `RUSTUP_HOME` и права для пользователя,
под которым агент реально работает. HOME рабочего пользователя может отличаться
от пользователя-владельца workspace: установка только в `/root/.cargo` не
гарантирует доступ к toolchain из рабочей сессии.

Windows target, присутствующий в текущем rustup, для Linux workspace gates не
обязателен. Его установка сама по себе не обеспечивает Windows SDK/linker.

## 4. Системные зависимости, которые нужно сохранить в новом image

После смены базовой ОС перенести следующие зависимости через её пакетный менеджер.
Указанные имена относятся к Debian/Ubuntu-подобной базе:

```text
build-essential
pkg-config
libssl-dev
libgtk-3-dev
libwebkit2gtk-4.1-dev
libayatana-appindicator3-dev
librsvg2-dev
poppler-utils
qpdf
git
curl
ca-certificates
python3
```

- **Tauri GUI:** GTK/WebKit/AppIndicator/SVG development packages нужны для
  `cargo build --workspace` и GUI-тестов. Проверка только CLI не обнаружит их отсутствие.
- **Poppler:** `pdftoppm`, `pdfinfo`, `pdftotext` нужны для растеризации, геометрии
  и проверки PDF-экспорта. Сейчас установлен Poppler **25.03.0**.
- **qpdf:** нужен тестам зашифрованных PDF; сейчас **12.2.0**. Без него часть
  проверок пропускается, поэтому одного зелёного `cargo test` недостаточно для
  подтверждения одинакового покрытия в разных image.
- **C/C++ toolchain:** требуется в том числе для bundled SQLite. Сейчас GCC
  **14.2.0**; отдельной выявленной необходимости повышать его версию нет.
- **CMake:** нужен, если внутри контейнера собирается llama.cpp; текущий
  **3.31.6** достаточен для выполненной работы. Ninja можно добавить при выборе
  Ninja generator; он не обязателен для сборки через Makefiles.
- **Python:** probe использует стандартную библиотеку и рассчитан на Python
  **3.9+**; текущий **3.13.5** подходит. Системный `torch` для CPU/GGUF-проверок
  не требуется.
- **Node.js:** нужен для `node --test` и `node --check`; в текущей сессии
  **26.13.0**, установлен не через пакет `nodejs` в dpkg. При пересборке сохранить
  явный источник и pin Node, а не предполагать, что его поставит `apt`.
  Frontend статический, npm/bundler для этих проверок не нужен.
- **Pandoc:** добавить, если проверяется GUI-экспорт Markdown → DOCX/ODT и другие
  pandoc-форматы. Для OCR и основных workspace gates он не обязателен.
- **actionlint:** полезно включить фиксированную версию для проверки workflows;
  в сессии бинарник был загружен в `/tmp/opencode`, что не переживёт новый контейнер.

Кроме glibc и закрепления Rust, по этим инструментам не выявлено обязательного
повышения версии: важно не потерять их при смене базового образа.

## 5. Данные, память и внешние сервисы

### Локальная CPU-проверка

- Закреплённые AD-Q4_K и F16 projector занимают примерно **2.85 GB** вместе,
  дополнительно нужны engine cache, Cargo cache, build outputs и временные страницы.
- Один настоящий трёхстраничный CPU-прогон достиг **9.66 GiB VmHWM**. Для его
  повторения выделять контейнеру порядка **16 GiB RAM или больше** с учётом
  остальных процессов. Это ориентир одного прогона, не гарантия для длинных документов.
- Модели и tool cache размещать в writable volume с явными путями. По умолчанию
  cache приложения привязан к каталогу executable; `--model-dir` задаёт model
  cache. В текущем коде resolver tools также использует installation-local root,
  поэтому нельзя считать, что один `--model-dir` перенаправляет все tool caches.
- `/tmp/opencode` и содержимое writable layer не считать постоянным хранилищем
  между контейнерами. Многогигабайтные веса удобнее сохранять отдельно от image.

### SGLang/GPU и живой GUI

Их отсутствие не исправляется одним обновлением glibc/Rust:

- Для GPU нужен подходящий GPU/driver на Docker host и предоставленный контейнеру
  доступ через соответствующий container runtime. В текущей сессии usable GPU
  не был доступен. Одной установки CUDA-пакетов в image недостаточно.
- Для официального SGLang OCR2 нужен отдельный совместимый Python/CUDA/PyTorch
  stack, **customized wheel** из upstream OCR2 и processor из `to_str()` этой же
  версии. Обычный `pip install sglang` не устанавливает проверенный OCR2 backend.
  Следует выделить отдельно закреплённое GPU-окружение или provisioned endpoint.
- Для живого Tauri-сеанса нужен display/session (X11/Wayland и необходимые
  runtime-сервисы). Xvfb может помочь headless automation, но сам по себе не
  подтверждает ручную desktop-приёмку.

## 6. Проверка нового image

Выполнить от имени рабочего пользователя контейнера:

```bash
getconf GNU_LIBC_VERSION
rustc --version --verbose
cargo --version
rustup show active-toolchain
rustup component list --installed
node --version
python3 --version
pkg-config --modversion gtk+-3.0 webkit2gtk-4.1
command -v pdftoppm pdfinfo pdftotext qpdf
```

Проверить закреплённый engine по его реальному пути:

```bash
/path/to/pinned/llama-server --version
/path/to/pinned/llama-server --help
```

Затем из корня репозитория:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo doc --workspace --no-deps --locked
cargo build --workspace --locked
node --test gui/tests/*.test.mjs
python3 -B scripts/ocr2_probe.py self-test
```

После зелёных gates повторить **настоящий** CPU-прогон из
[OCR2_LOCAL_ACCEPTANCE.md](OCR2_LOCAL_ACCEPTANCE.md) уже **без**
`--isolated-glibc`. Зафиксировать base image digest, libc, toolchain, engine/model
hashes и новые raw/metrics. Успех `--version` и unit tests не заменяет inference
и не переводит backend в `verified` автоматически.

## Источники

- Требования проекта: `Cargo.toml`, `gui/src-tauri/Cargo.toml`.
- Реальные измерения: [OCR2_LOCAL_ACCEPTANCE.md](OCR2_LOCAL_ACCEPTANCE.md).
- [Docker: build best practices и pin базового image](https://docs.docker.com/build/building/best-practices/).
- [Rustup: profiles](https://rust-lang.github.io/rustup/concepts/profiles.html).
