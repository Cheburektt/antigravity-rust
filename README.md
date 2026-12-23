<div align="center">

<img src="assets/icon.png" alt="Antigravity Rust" width="76" />

# Antigravity Rust

**Нативный клиент для Google Antigravity 2.43.0 на Rust + WebView2 (без Electron)**  
*Lightweight native desktop host for Google Antigravity 2.43.0 built with Rust + WebView2 (Windows)*

[![Version](https://img.shields.io/badge/Antigravity-v2.43.0-3b82f6?style=for-the-badge)](https://github.com/Cheburektt/antigravity-rust/releases)
[![Rust](https://img.shields.io/badge/Rust-Native%20Win32-orange?style=for-the-badge&logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6?style=for-the-badge&logo=windows)](https://github.com/Cheburektt/antigravity-rust/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-22c55e?style=for-the-badge)](LICENSE)

[**🇷🇺 Русский**](#-русский) · [**🇬🇧 English**](#-english) · [**⬇️ Скачать / Download**](https://github.com/Cheburektt/antigravity-rust/releases/latest)

<br />

<img src="docs/screenshot.png" alt="Antigravity Rust Window" width="100%" />

</div>

---

## 🇷🇺 Русский

**Antigravity Rust** — это полная замена тяжёлой Electron-оболочки (`Antigravity.exe`) на нативный хост на **Rust (`tao` + `wry` / Edge WebView2)**.  
Вся логика ИИ, чаты, аккаунты и агенты работают через родной официальный `language_server.exe` без модификации бэкенда.

> **Важно:** в репозитории и релизах **нет проприетарных бинарников Google** (`language_server.exe`). Клиент автоматически использует официальный `language_server.exe`, уже установленный на твоём ПК.

---

### 📊 Сравнение с оригинальным Electron (честный замер 1-в-1 на Windows, без аддонов)

*Оба клиента замерены в одинаковых условиях (Windows 11 x64, без аддонов, 12 секунд после холодного старта в чистом профиле):*

| Метрика | Официальный Electron (`Antigravity.exe`) | Antigravity Rust (`antigravity-rust.exe`) | Разница |
| :--- | :---: | :---: | :---: |
| **Размер бинарника хоста** | `235.3 МБ` | **`4.80 МБ`** | **в 49× меньше** |
| **Размер установщика** | `~150+ МБ` | **`2.34 МБ`** (Lite SFX) | **в 64× меньше** |
| **Появление окна / повторное из трея** | `649 мс` / перезапуск | **`40–45 мс`** / **`~0.1–0.2 с`** из трея | **в 15× быстрее** |
| **Готовность окна + WebView/Renderer + LS** | `~1140 мс` | **`531–553 мс`** (параллельный старт + `AboveNormal` буст) | **в 2.1× быстрее** |
| **RAM главного процесса хоста** | `106.9 МБ` Private / `151.1 МБ` WorkingSet | **`~10 МБ`** Private / **`5–15 МБ`** WorkingSet | **в 10–30× меньше** |
| **Суммарная RAM оболочки (без `language_server`, со всеми плагинами)** | `973.8 МБ` WorkingSet (`8` процессов) | **`832.6 МБ`** WorkingSet (`~555 МБ` до плагинов, `Low` в трее/свёрнутом виде) | **`-141 МБ` в работе, ниже в трее** |
| **CPU хоста в простое** | периодические пробуждения Node/Electron | **`~0.0%`** (событийный Win32 + Tokio, `EcoQoS` в трее) | без поллинга |

> *Примечание: официальный бэкенд `language_server.exe` от Google одинаковый в обеих версиях (`~700–1900 МБ` в зависимости от открытых чатов и индексации) и в таблицу оболочки отдельно не входит. Во время загрузки оба процесса получают приоритет `AboveNormal`, в открытом активном окне хост и WebView2 работают без троттлинга (`Normal`, без EcoQoS) для максимальной плавности, а при сворачивании или скрытии в трей автоматически включаются Windows 11 `EcoQoS` и `MemoryUsageLevel::Low`.*

---

### ⬇️ Как установить (2 шага)

| Шаг | Действие | Пояснение |
| :---: | :--- | :--- |
| **1** | Установи официальный **Google Antigravity** (если ещё не установлен) | Нужен только его официальный `language_server.exe`. Все чаты и логин хранятся в общем `%APPDATA%\Antigravity`. |
| **2** | Скачай и запусти [**`Antigravity_Rust_Setup.exe`**](https://github.com/Cheburektt/antigravity-rust/releases/latest) (`2.34 МБ`) | Поставит `antigravity-rust.exe` в `%LOCALAPPDATA%\Programs\AntigravityRust`, создаст ярлыки на Рабочем столе и в «Пуске», а также `Uninstall.exe` для чистого удаления. |

*Если Windows SmartScreen покажет предупреждение о неподписанном файле — нажми **«Подробнее» → «Выполнить в любом случае»**, либо собери проект сам из исходников ниже.*

#### Где клиент ищет `language_server.exe` (в порядке приоритета)

| Приоритет | Источник / Путь |
| :---: | :--- |
| 1 | Аргумент командной строки `--ls-bin "<путь>"` |
| 2 | Переменная окружения `ANTIGRAVITY_LS_BIN` |
| 3 | `%LOCALAPPDATA%\Programs\Antigravity\resources\bin\language_server.exe` |
| 4 | `%LOCALAPPDATA%\Programs\antigravity\resources\bin\language_server.exe` |
| 5 | `%ProgramFiles%\Antigravity\resources\bin\language_server.exe` |
| 6 | Рядом с `antigravity-rust.exe` (`resources\bin\language_server.exe`, fallback) |

---

### ✨ Возможности хоста

| Компонент | Реализация |
| :--- | :--- |
| **Двухфазный старт и плавность без лагов** | Во время загрузки хост и `language_server` получают `AboveNormal` (`40 мс` окно, `~530–550 мс` параллельный старт без двойной навигации); в открытом окне — полная отзывчивость (`Normal`, без EcoQoS и без сброса кэша при переключении окон), неблокирующий `StorageManager`, отключение `SpareRendererForSitePerProcess` / `BackForwardCache` и ленивый `wcv_web_context`. |
| **Нативный системный трей (Win32)** | Кнопка `×` прячет окно в трей (`Shell_NotifyIconW`, WebView2 сразу в `Low` + EcoQoS) без убийства `language_server`; ЛКМ по иконке в трее или повторный клик по ярлыку (`Local\AntigravityRustWakeEvent`) мгновенно (`~0.1–0.2 с`) открывает готовые чаты; ПКМ → «Открыть Antigravity» / «Выход». |
| **Безрамочное окно** | Кастомный заголовок как в оригинале (`customWindowControls`), скругление DWM (`DWMWCP_ROUND`), перетаскивание, двойной клик для maximize, ресайз по всем 8 краям, встроенная иконка окна и `.exe`. |
| **Single-Instance Lock** | Именованный Win32-мьютекс `Local\AntigravityRustSingleInstance`: повторный запуск фокусирует открытое окно вместо конфликта профиля WebView2 (отключается при `--data-dir`). |
| **Автоперезапуск `language_server`** | Фоновый монитор: при падении `language_server.exe` перезапускает его (до 3× за 60с), при коде выхода `42` (2.39.0 self-restart) перезапускает мгновенно, запрашивает новый `bootstrapToken` и обновляет WebView2. |
| **Автоопределение версии и MCP** | Автоматически считывает версию из `app.asar` рядом с `language_server.exe` для `--override_ide_version`, прокидывает `CHROME_DEVTOOLS_MCP_JS` и обрабатывает `ANTIGRAVITY_OPEN_URL`. |
| **Безопасный TLS** | Самоподписанные сертификаты принимаются **строго** для loopback (`127.0.0.1`, `localhost`, `[::1]`) через `ICoreWebView2_14::add_ServerCertificateErrorDetected`; для всех внешних сайтов работает полная проверка TLS. |
| **Файловый проводник, микрофон и диалоги** | `shell:reveal-in-file-picker` (`explorer /select`), `app:relaunch`, `desktopMic` (`ms-settings:privacy-microphone`), нативные диалоги (`rfd` с привязкой к HWND), тёмное контекстное меню. |
| **Нативные уведомления** | Windows Toast Notifications через WinRT (`ToastNotificationManager`) + открытие настроек уведомлений Windows (`ms-settings:notifications`). |
| **Системный мини-плеер (Always-on-Top)** | Отдельное нативное безрамочное окно `Orbit Mini Player` поверх всех окон Windows (`webview2-mini` с изолированным `WebContext`, скругление DWM, скрыто из панели задач, перетаскивание, ресайз по 8 краям, размытие при наведении, кнопки управления через `__wry_ipc`). |
| **Модульная система аддонов** | Полностью независимый загрузчик съёмных аддонов из `%USERPROFILE%\.gemini\antigravity\rust-addons\*\addon.json` (Bearer-авторизация, SSE `/events`, прокси `agy-theme://` с `Range 206`, передача `--parent-hwnd`). Сам хост на 100% чистый. |

---

### 🛠️ Аргументы CLI и переменные окружения

| Параметр | Описание |
| :--- | :--- |
| `--ls-bin <PATH>` | Явно указать путь к `language_server.exe` |
| `--data-dir <DIR>` | Использовать изолированную папку профиля WebView2 и логов (позволяет запускать второе окно для тестов) |
| `--self-test` | Быстрая самопроверка без открытия GUI (поиск LS, `HostBridge`, `bootstrapToken`, `storage`) |
| `ANTIGRAVITY_LS_BIN` | Переменная окружения с путём к `language_server.exe` |
| `F12` / `Ctrl+` / `Ctrl-` / `Ctrl+0` | Горячие клавиши: DevTools и масштабирование интерфейса |

---

### 🏗️ Архитектура проекта

| Файл / Папка | Назначение |
| :--- | :--- |
| `src/main.rs` | Главное окно `tao`, WebView2 (`wry`), Single-Instance Lock, кастомные протоколы, хоткеи, сохранение геометрии окна |
| `src/language_server.rs` | Автопоиск, запуск, передача `host_bridge_token` через `stdin`, `POST /auth/mint` и автоперезапуск при краше |
| `src/host_bridge.rs` | Локальный `HostBridgeService` (`GetUpdateStatus` / `ApplyUpdate`, JSON + Protobuf, Bearer-авторизация) |
| `src/ipc.rs`, `src/preload.rs` | Мост `window.*` API (`nativeStorage`, `dialog`, `shell`, `electronNative`, `wcvBrowser`, `mcpAppViews`, WinRT Toast) |
| `src/storage.rs` | Неблокирующий `StorageManager` с фоновым коалесирующим сбросом `%APPDATA%\Antigravity\app_storage.json` и `window_state.json` |
| `src/tray.rs` | Нативный системный трей Win32 (`Shell_NotifyIconW`, меню «Открыть Antigravity» / «Выход», автовосстановление при перезапуске Explorer) |
| `src/mini_player.rs` | Нативное always-on-top окно мини-плеера поверх всех окон Windows (изолированный `WebContext`, `__wry_ipc`, ресайз/перетаскивание) |
| `src/addons.rs` | Универсальный загрузчик внешних сайдкар-аддонов (`addon.json`, HTTP/SSE-прокси, `agy-theme://`) |
| `src/mcp_views.rs` | Реестр дочерних `wcv` WebView2 и протоколов `agy-mcp-app://`, `plugin://`, `agy-favicon://` |
| `vendor/wry/` | Локальный патч `wry` (`window.__wry_ipc` вместо конфликтующего `window.ipc` + loopback-only TLS hook) |
| `installer_build/Setup.cs` | Исходный код графического SFX-установщика и `Uninstall.exe` (C# / WinForms, .NET Framework 4.x) |
| `scripts/build-installer.ps1` | Скрипт сборки Lite-установщика `Antigravity_Rust_Setup.exe` + автоматический `--self-test` |

---

### 🔨 Сборка из исходников

**Требования:** Windows 10/11 (x64), [Rust (MSVC toolchain)](https://rustup.rs/), Microsoft Edge WebView2 Runtime (обычно уже встроен в Windows).

```powershell
# 1. Клонировать репозиторий
git clone https://github.com/Cheburektt/antigravity-rust.git
cd antigravity-rust

# 2. Собрать релизный бинарник (target\release\antigravity-rust.exe)
cargo build --release

# 3. Проверить работу без открытия окна
.\target\release\antigravity-rust.exe --self-test

# 4. Собрать графический установщик (release-out\Antigravity_Rust_Setup.exe)
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

---

## 🇬🇧 English

**Antigravity Rust** is a lightweight native Windows desktop host for **Google Antigravity v2.43.0**, written in **Rust + WebView2 (`tao` + `wry`)** to replace the heavy Electron shell (`Antigravity.exe`) while keeping the official `language_server.exe` backend completely untouched.

> **Disclaimer:** This repository and its releases do **not** include any proprietary Google binaries (`language_server.exe`). You must have official Google Antigravity installed; Antigravity Rust automatically detects and launches its `language_server.exe`.

### 📊 Quick Comparison (Clean 1-to-1 Benchmark on Windows 11 x64, No Addons)

| Metric | Official Electron (`Antigravity.exe`) | Antigravity Rust (`antigravity-rust.exe`) |
| :--- | :---: | :---: |
| **Host Binary Size** | `235.3 MB` | **`4.85 MB`** (`2.34 MB` Lite Installer) |
| **Window First Paint / Tray Reopen** | `649 ms` / cold restart | **`40–45 ms`** / **`~0.1–0.2 s`** from tray |
| **Window + WebView + LS Ready** | `~1140 ms` | **`531–553 ms`** (parallel boot + `AboveNormal` boost) |
| **Main Host Process RAM** | `106.9 MB` Private (`151.1 MB` WorkingSet) | **`~10 MB`** Private (**`5–15 MB`** WorkingSet in EcoQoS) |
| **Total Shell RAM (excl. `language_server`, active w/ plugins)** | `973.8 MB` WorkingSet (`8` procs) | **`832.6 MB`** WorkingSet (`~555 MB` before plugins; `Low` in tray/idle) |
| **Idle Host CPU** | Periodic Node/Electron wakeups | **`~0.0%`** (Win32 + Tokio + Windows 11 EcoQoS) |

> *Both clients run the exact same official Google `language_server.exe` backend (`~700–1900 MB` depending on active chats), excluded from the shell totals above. During startup, host & `language_server` get `AboveNormal` priority; after load completes, they drop to `Normal`, the host enables Windows 11 EcoQoS (`~5 MB` WorkingSet), and closing (`×`) hides to the native Win32 system tray (`MemoryUsageLevel::Low`) for instant `<0.2s` reopen (use tray right-click → Quit to exit completely).*

### ⚡ Quick Start (Windows 10/11 x64)

1. Install official **Google Antigravity** (required for its `language_server.exe`).
2. Download and run [**`Antigravity_Rust_Setup.exe`**](https://github.com/Cheburektt/antigravity-rust/releases/latest) (`2.34 MB`).
3. Launch **Antigravity Rust** from the Desktop or Start Menu — your existing login, chats, and settings in `%APPDATA%\Antigravity` are picked up automatically.

### 🔨 Build From Source

```powershell
git clone https://github.com/Cheburektt/antigravity-rust.git
cd antigravity-rust
cargo build --release
.\target\release\antigravity-rust.exe --self-test
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

---

## 📄 License

Distributed under the [MIT License](LICENSE).  
*Not affiliated with or endorsed by Google.*
