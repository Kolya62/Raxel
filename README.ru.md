<div align="center">

<img src="assets/icon.svg" width="96" alt="Иконка Raxel">

# Raxel

**Быстрый файловый менеджер для Android на Rust**

[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Android%208%2B-3DDC84?logo=android&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-1.100%2B-orange?logo=rust)
[![Release](https://img.shields.io/github/v/release/Kolya62/Raxel)](https://github.com/Kolya62/Raxel/releases/latest)

[English](README.md) · Русский

<img src="docs/screenshots/home.png" width="200" alt="Главный экран">&nbsp;
<img src="docs/screenshots/storage.png" width="200" alt="Просмотр файлов">&nbsp;
<img src="docs/screenshots/analysis.png" width="200" alt="Анализ памяти">

</div>

Интерфейс и логика Raxel написаны на Rust с помощью [egui](https://github.com/emilk/egui).
Kotlin используется только для вызовов платформы: разрешений, интентов, поверхности для видео, менеджера пакетов и фоновой службы.

## Скачать

Свежий APK лежит в разделе **[Releases](https://github.com/Kolya62/Raxel/releases/latest)**. Он работает на Android 8.0 и новее с процессорами arm64-v8a, armeabi-v7a и x86_64.

## Возможности

| | |
|---|---|
| 📁 **Файлы** | Внутренняя память, SD-карты и USB-накопители. Список и сетка, сортировка, скрытые файлы, путь в виде «хлебных крошек», поиск |
| 📋 **Операции** | Копирование, перемещение, удаление, переименование и создание с прогрессом, отменой и разрешением конфликтов. Даты файлов сохраняются |
| 🗜️ **Архивы** | Просмотр и распаковка zip, rar (через [rarust](https://github.com/Kolya62/rarust) на чистом Rust), tar, gz, xz и bz2, включая пароли и многотомные архивы. Создание zip с выбором метода, уровня сжатия, пароля AES-256 и разбиением на тома |
| 🖼️ **Медиа** | Встроенный просмотрщик изображений, музыкальный плеер с эквалайзером и видеоплеер с аппаратным декодированием |
| ☁️ **Облака** | Dropbox, Google Drive, Яндекс.Диск и Box через OAuth 2.0 |
| 🌐 **Сеть** | Клиенты FTP/FTPS, SFTP, WebDAV и SMB 2/3 |
| 💻 **Доступ с ПК** | Встроенный FTP-сервер для памяти телефона |
| 📊 **Анализ** | Занятое место по категориям и самые большие файлы |
| 📦 **Приложения** | Запуск, удаление, переход в настройки, резервная копия APK |
| 🔓 **Расширенное** | Режим root и доступ к `Android/data` / `obb` через отладку по Wi‑Fi без root |
| 🌍 **48 языков** | Язык берётся из системы автоматически, если его нет — английский |
| 🎨 **Темы** | Светлая, тёмная или как в системе |

## Скриншоты

<p align="center">
<img src="docs/screenshots/drawer.png" width="200" alt="Боковое меню">&nbsp;
<img src="docs/screenshots/cloud.png" width="200" alt="Облачные аккаунты">&nbsp;
<img src="docs/screenshots/settings.png" width="200" alt="Настройки">
</p>

## Сборка

Понадобятся:
- Rust 1.100 или новее с целями `aarch64-linux-android`, `armv7-linux-androideabi` и `x86_64-linux-android`
- [`cargo-ndk`](https://github.com/bbqsrc/cargo-ndk)
- Android SDK с NDK 26.3
- JDK

```bash
cd android
./gradlew assembleRelease
```

Перед упаковкой Gradle запускает `cargo ndk` для каждой архитектуры.

Ключи API облаков встраиваются при сборке. Они берутся из переменных окружения или из файла `android/cloud-keys.properties`, который в репозиторий не попадает. Переменные: `RAXEL_DROPBOX_ID` / `_SECRET`, `RAXEL_GOOGLE_ID`, `RAXEL_YANDEX_ID` / `_SECRET` и `RAXEL_BOX_ID` / `_SECRET`. Если ключей нет, пользователь может ввести свои в приложении.

Предпросмотр на компьютере и тесты описаны в [docs/testing.md](docs/testing.md).

## Структура проекта

| Крейт | Назначение |
|---|---|
| `crates/raxel-vfs` | Трейт `Vfs` и локальная файловая система |
| `crates/raxel-core` | Файловые операции, сортировка, типы файлов, индекс медиа, архивы |
| `crates/raxel-media` | Декодирование и вывод звука |
| `crates/raxel-net` | Клиенты FTP, SFTP, WebDAV, SMB и облаков |
| `crates/raxel-ftpd` | FTP-сервер для «Доступа с ПК» |
| `crates/raxel-app` | Интерфейс на egui, переводы и платформенный слой Android/ПК (`libraxel.so`) |
| `rar-parser` | [rarust](https://github.com/Kolya62/rarust), распаковщик RAR на чистом Rust |
| `android/` | Gradle-проект: `MainActivity` (GameActivity) и службы |

## Лицензия

Raxel — свободное ПО под лицензией [GNU General Public License v3.0 или новее](LICENSE).
