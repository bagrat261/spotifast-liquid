<p align="center">
  <img src="docs/assets/images/logo.svg" alt="Spotifast Liquid logo" width="88" height="88">
</p>

<h1 align="center">Spotifast Liquid</h1>

<p align="center">
  <strong>Быстрый нативный форк <a href="https://github.com/crmne/spotifast">Spotifast</a> на Rust (egui + OpenGL).</strong><br>
  Встроенный Liquid Karaoke, Liquid Glass, выборочный SNI-маршрут без VPN/WARP, app-only SOCKS5/HTTP прокси и строгий режим Soloist-only.
</p>

<p align="center">
  <a href="https://github.com/bagrat261/spotifast-liquid/releases"><strong>Скачать Pre-release (Windows x64)</strong></a> ·
  <a href="#быстрый-старт-windows-x64">Быстрый старт</a> ·
  <a href="#что-добавлено-в-форке">Возможности</a> ·
  <a href="#сеть-sni-без-vpn-и-socks5http-прокси">Сеть и SNI</a> ·
  <a href="#благодарности-и-использованные-проекты">Благодарности</a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Built_with-Rust-1ed760" alt="Built with Rust"></a>
  <a href="https://github.com/bagrat261/spotifast-liquid/releases"><img src="https://img.shields.io/badge/Release-Pre--release%20Beta-blue" alt="Pre-release Beta"></a>
  <a href="https://github.com/crmne/spotifast"><img src="https://img.shields.io/badge/Forked_from-crmne%2Fspotifast-24292f" alt="Forked from crmne/spotifast"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-1ed760" alt="MIT license"></a>
</p>

> **Статус проекта (Pre-release / Beta):** Spotifast Liquid — независимый открытый форк [crmne/spotifast](https://github.com/crmne/spotifast) (база `v0.18.0` @ `f2c2d40a`, лицензия MIT). Без Electron и встроенного браузера, без обхода DRM или рекламы, без модификации системного DNS, файла `hosts` и установленного официального Spotify. Для воспроизведения музыки требуется **Spotify Premium**.

![Spotifast interface](docs/screenshot.png)

---

## Что добавлено в форке

Все базовые возможности оригинального [Spotifast](https://github.com/crmne/spotifast) (нативный интерфейс `egui`, библиотека, поиск, плейлисты, Spotify Connect, очередь, Winamp-миниплеер, горячие клавиши, системный трей) сохранены. Поверх них добавлено:

| Направление | Что умеет Spotifast Liquid |
|---|---|
| **SNI-режим без VPN и WARP** | Выборочная маршрутизация в стиле `curl --resolve` строго для 7 точных доменов Spotify на порту `443` со штатной проверкой TLS-сертификатов (`rustls`). Автоматический подбор самого быстрого рабочего IP без токенов с реальной проверкой геоблока (`HEAD accounts.spotify.com/en/login -> 200 OK`, отсеивание `why-not-available`) и строгим `fail-closed` при сбое. |
| **Строгий режим Soloist-only (`--no-librespot`)** | При включённом официальном плеере **Spotify Soloist** или флаге `--no-librespot` встроенный `librespot` полностью заблокирован ещё до восстановления сессии и не открывает ни одного сетевого соединения к аккаунту Spotify — даже если в системном хранилище остался старый playback-грант. |
| **App-only SOCKS5 / HTTP прокси** | Встроенный локальный loopback HTTP `CONNECT`-мост (`src/proxy_bridge.rs`) с поддержкой **SOCKS5** (удалённый DNS RFC 1928 + авторизация RFC 1929 — например, Cloudflare WARP в режиме `warp-cli mode proxy` на `127.0.0.1:40000`) и аутентифицированных HTTP-прокси только для этого приложения. |
| **Встроенный Liquid Karaoke** | Автоматическая подгрузка синхронизированных текстов песен (**User Edits → Local Files → LRCLIB → Custom LRCLIB**), прогрессивная пословная/построчная подсветка, плавная пружинная прокрутка, ромадзи/фуригана/Хангыль/кириллица, встроенный редактор таймингов (**Tap-to-Sync**, Undo/Redo, экспорт TTML/ELRC/LRC) и точный FPS-пейсер (`30 / 60 / 120 / 144 / 240 FPS`). |
| **Liquid Glass и менеджер тем** | GPU-шейдеры подложки обложки (OpenGL), темы **Original / Dark / OLED (`#000000`) / Light**, настраиваемые RGB-схемы с живым предпросмотром, импорт/экспорт цветовых схем `color.ini` и нулевое потребление CPU в свёрнутом состоянии. |
| **Опциональные расширения (экспериментально)** | Изолированная песочница QuickJS (`rquickjs`, без WebView/Chromium) с жёсткими лимитами памяти и полным запретом доступа к токенам OAuth и файловой системе. В текущей ветке остаётся опциональной; главный приоритет форка — нативный интерфейс и встроенный Liquid Karaoke. |

---

## Быстрый старт (Windows x64)

### 1. Установка (рекомендуется) или портативная версия
1. Открой раздел [**Releases**](https://github.com/bagrat261/spotifast-liquid/releases) и скачай установщик **`spotifast-v0.18.1-liquid.1-x86_64-pc-windows-msvc-setup.exe`**.
   - Устанавливается в `%LOCALAPPDATA%\Programs\Spotifast Liquid` **без прав администратора**.
   - Создаёт ярлыки меню «Пуск» и рабочего стола (`Spotifast Liquid`, `Spotifast Liquid (Direct or Proxy)`, `Spotifast Liquid (Check SNI)`).
   - Поддерживает **автоматические обновления прямо внутри приложения** из `bagrat261/spotifast-liquid` (включая pre-release сборки) с проверкой Ed25519-подписи (`checksums.txt.sig`).
2. **Альтернатива (портативный ZIP):** скачай `spotifast-v0.18.1-liquid.1-x86_64-pc-windows-msvc.zip` и распакуй весь архив в любую папку (не запускай файлы прямо внутри ZIP-архива).
3. Дополнительные библиотеки и рантаймы не требуются — бинарник использует только встроенные системные DLL Windows.

### 2. Запуск без VPN и WARP (SNI + Soloist-only)
После установки открой ярлык **Spotifast Liquid** (в меню «Пуск» или на рабочем столе). Он запускает:
```bat
spotifast.exe --no-librespot --sni-list "%LOCALAPPDATA%\Programs\Spotifast Liquid\sni-proxies.txt"
```
Для работы без SNI (напрямую или через локальный SOCKS5/HTTP прокси) используй ярлык **Spotifast Liquid (Direct or Proxy)**, а для проверки адресов — **Spotifast Liquid (Check SNI)** (`Check-SNI.cmd`).

Приложение автоматически проверит список кандидатов из `sni-proxies.txt`, отсеет геоблокированные адреса и выберет самый быстрый рабочий SNI-маршрут.

### 3. Первый вход в Spotify (OAuth)
1. Как и в оригинальном Spotifast, для Web API нужен личный **Client ID** (создаётся за 2 минуты, требуется Spotify Premium):
   - Открой [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) → **Create app**.
   - Укажи Redirect URI: `http://127.0.0.1:8989/login` и отметь **Web API**.
   - Скопируй **Client ID** в окно входа Spotifast Liquid и нажми **Sign in with Spotify**.
2. **Важный нюанс про первый вход:** страница подтверждения входа открывается в твоём обычном системном браузере, который использует собственную сеть (а не SNI-маршрут Spotifast).
   - Если в браузере без VPN открывается `why-not-available`, пройди вход **один раз** в браузере с VPN/прокси (либо скопируй ссылку авторизации в браузер с доступом).
   - После успешного входа токены обновляются уже внутри Spotifast Liquid через SNI — **VPN и WARP больше не нужны**.

### 4. Настройка плеера Spotify Soloist
1. После входа в мастере настройки выбери **Spotify Soloist** (официальный плеер Spotify) и следуй подсказкам на экране.
2. При запуске через ярлык **Spotifast Liquid** / `--no-librespot` (а также при включённом `soloist_enabled`) встроенный `librespot` полностью заблокирован и не делает ни одного запроса к твоему аккаунту.

### 5. Портативный режим
Файл `spotifast-portable.txt` рядом с `spotifast.exe` включает портативный режим: все настройки, кэш и данные хранятся в папке `spotifast-data\` рядом с программой. Если хочешь использовать стандартный профиль Windows (`%APPDATA%\paolino\spotifast`), просто удали `spotifast-portable.txt`.

---

## Сеть: SNI без VPN и SOCKS5/HTTP прокси

### Вариант A: SNI-режим без VPN/WARP (по умолчанию в лаунчере)
- Файл `sni-proxies.txt` содержит список проверенных публичных SNI-адресов; его можно свободно редактировать в Блокноте (`#` — комментарии).
- Чтобы проверить, какие адреса сейчас отвечают, запусти **`Check-SNI.cmd`** (или `spotifast.exe --sni-list sni-proxies.txt --sni-check`).
- Также SNI-адреса можно вводить и переключать прямо в интерфейсе: **Settings → Proxy → Experimental SNI mode (without WARP, session only)**.
- **Безопасность и границы:**
  - Маршрутизация применяется только внутри процесса Spotifast и только для 7 точных доменов Spotify (`api.spotify.com`, `accounts.spotify.com`, `spclient.wg.spotify.com`, `api-partner.spotify.com`, `apresolve.spotify.com`, `login5.spotify.com`, `clienttoken.spotify.com`) на порту `443`.
  - Штатная проверка TLS-сертификатов (`rustls` + системные корни Windows) **никогда не отключается**.
  - При проверке (`Probing`) и отказе (`Failed`) все внешние запросы приложения (API, тексты LRCLIB, обновления) работают по принципу `fail-closed` и не утекают в обход.
  - Системный DNS, файл `hosts` и сохранённые настройки `settings.json` не изменяются.
  - **Spotify Soloist** работает как отдельный официальный процесс Spotify со своим сетевым стеком (на большинстве провайдеров воспроизведение Soloist работает напрямую, пока Web API идёт через SNI).

### Вариант B: Локальный SOCKS5 / HTTP прокси (включая Cloudflare WARP)
Если публичные SNI-адреса не подходят или ты предпочитаешь собственный прокси / бесплатный Cloudflare WARP только для Spotifast (без системного VPN):
1. Переведи Cloudflare WARP в локальный прокси-режим:
   ```powershell
   warp-cli mode proxy
   warp-cli proxy port 40000
   warp-cli connect
   ```
2. Запусти `spotifast.exe` без `--sni-list` (или нажми **Disable SNI** в настройках), открой **Settings → Proxy**, выбери **SOCKS5** (или **HTTP**), укажи `127.0.0.1` и порт `40000`.
3. Встроенный loopback-мост (`src/proxy_bridge.rs`) поддерживает SOCKS5 с удалённым DNS (RFC 1928), авторизацию (RFC 1929) и HTTP Basic Auth, ограничивая туннель только доменами Spotify и аудио-CDN.

### Основные CLI-флаги форка
```text
--no-librespot              Полностью заблокировать встроенный librespot на всю сессию (только Web API + Soloist)
--sni-ip <IP|HOST=IP>       Включить SNI-режим с указанным IP или привязкой host=IP (можно повторять)
--sni-list <FILE>           Загрузить список SNI-кандидатов из текстового файла
--sni-host <HOST>           Ограничить SNI конкретными разрешёнными доменами Spotify
--sni-check                 Проверить SNI-кандидатов без токенов, вывести отчёт и выйти без GUI
--extensions-safe-mode      Запустить с отключёнными JS-расширениями
--disable-extensions        Полностью отключить хост расширений на эту сессию
```

---

## Сборка из исходников

Требуется Rust (`rust-version = 1.98`, edition `2024`).

```sh
# Быстрая сборка без MilkDrop (C++/CMake) и без нативного аудио-адаптера Soloist (воспроизведение Soloist работает полностью)
cargo build --release --no-default-features --features extensions

# Запуск целевых тестов сетевого моста, SNI-режима и блокировки librespot
cargo test --no-default-features --features extensions,demo --test experimental_sni_mode
cargo test --no-default-features --features extensions,demo --test network_proxy_without_vpn
cargo test --no-default-features --features extensions,demo --lib sni::
```

Подробная техническая документация и история этапов разработки:
- [`docs/CURRENT_STATE.md`](docs/CURRENT_STATE.md) — текущее состояние ветки и всех этапов (Phase 0.1–0.4.2)
- [`docs/_reference/how-it-connects.md`](docs/_reference/how-it-connects.md) — архитектура подключений, прокси, SNI и Soloist
- [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md) · [`docs/USER_TESTING_GUIDE.md`](docs/USER_TESTING_GUIDE.md) · [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)

---

## Благодарности и использованные проекты

Spotifast Liquid строится на работе замечательных открытых проектов:

- [**crmne/spotifast**](https://github.com/crmne/spotifast) (MIT) — оригинальный нативный клиент Spotifast, на базе которого создан этот форк. Все права авторов апстрима сохранены в [`LICENSE`](LICENSE).
- [**deyaros/station-mini-spotify**](https://github.com/deyaros/station-mini-spotify) (MIT) и [**Horohi/soloist-station-lite**](https://github.com/Horohi/soloist-station-lite) — вдохновение для разделения сетевого маршрута Spotify Web API и воспроизведения Soloist, а также подхода с выборочным SNI-подбором IP (реализовано с нуля на Rust со штатной проверкой TLS через `rustls`, без копирования исходного кода).
- [**Spotify Soloist**](https://spotifast.rocks/soloist/) — официальный плеер Spotify.
- [**Cloudflare WARP**](https://developers.cloudflare.com/warp-client/) — поддерживаемый локальный SOCKS5-прокси (`warp-cli mode proxy`) как альтернатива SNI.
- [**LRCLIB**](https://lrclib.net) — открытое API синхронизированных текстов песен.
- [**egui**](https://www.egui.rs) и [**fastframe**](https://fastframe.dev) — нативный GUI и системная интеграция на Rust.
- [**rquickjs**](https://github.com/DelSkayn/rquickjs) — опциональная встроенная песочница QuickJS.
- [**librespot**](https://github.com/librespot-org/librespot) — присутствует в базовом апстриме Spotifast (в режиме Soloist-only / `--no-librespot` полностью заблокирован).
- [**Inter**](https://rsms.me/inter/) (OFL) и [**Lucide**](https://lucide.dev) (ISC) — шрифт и иконки.

Spotifast Liquid является независимым проектом и не связан со Spotify AB. Spotify — торговая марка Spotify AB.
Распространяется под лицензией [MIT](LICENSE).
