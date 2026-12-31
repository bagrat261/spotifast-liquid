<p align="center">
  <img src="docs/assets/images/logo.svg" alt="Spotifast Liquid logo" width="88" height="88">
</p>

<h1 align="center">Spotifast Liquid</h1>

<p align="center">
  <strong>Быстрый нативный форк <a href="https://github.com/crmne/spotifast">Spotifast</a> на Rust (egui + OpenGL).</strong><br>
  Встроенный Liquid Karaoke, полнооконный Liquid Glass, выборочный SNI-маршрут без VPN/WARP, app-only SOCKS5/HTTP прокси и штатная поддержка Soloist + `librespot`.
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
  <a href="https://github.com/bagrat261/spotifast-liquid/releases"><img src="https://img.shields.io/badge/Releases-Windows%20x64-blue" alt="Spotifast Liquid для Windows x64"></a>
  <a href="https://github.com/crmne/spotifast"><img src="https://img.shields.io/badge/Forked_from-crmne%2Fspotifast-24292f" alt="Forked from crmne/spotifast"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-1ed760" alt="MIT license"></a>
</p>

> **Статус проекта (Pre-release / Beta):** Spotifast Liquid — чистый независимый открытый форк [crmne/spotifast](https://github.com/crmne/spotifast) (база `v0.19.0` @ `1ae9b885`, лицензия MIT). Без Electron и встроенного браузера, без обхода DRM или рекламы, без модификации системного DNS, файла `hosts` и установленного официального Spotify. Для воспроизведения музыки требуется **Spotify Premium**.

![Spotifast interface](docs/screenshot.png)

---

## Что добавлено в форке

Все базовые возможности оригинального [Spotifast](https://github.com/crmne/spotifast) (нативный интерфейс `egui`, библиотека, поиск, плейлисты, Spotify Connect, очередь, горячие клавиши, системный трей) сохранены. В **Spotifast Liquid** намеренно убраны скины Winamp/WMP и MilkDrop-визуализатор, чтобы интерфейс оставался чистым, лёгким и сфокусированным. Поверх базы добавлено:

| Направление | Что умеет Spotifast Liquid |
|---|---|
| **SNI-режим без VPN и WARP** | Выборочная маршрутизация в стиле `curl --resolve` строго для 7 точных доменов Spotify на порту `443` со штатной проверкой TLS-сертификатов (`rustls`). Автоматический подбор самого быстрого рабочего IP без токенов с реальной проверкой геоблока (`HEAD accounts.spotify.com/en/login -> 200 OK`, отсеивание `why-not-available`) и строгим `fail-closed` при сбое. |
| **Soloist + доступ Spotify (`librespot`) и опция `--no-librespot`** | Из коробки работает штатная схема оригинального Spotifast: воспроизведение через официальный **Spotify Soloist** (или встроенный плеер) плюс отдельная сессия **Доступ Spotify** для Blends, `Твои топ-миксы`, активности друзей и радио. При необходимости флаг `--no-librespot` полностью отключает `librespot` на всю сессию. |
| **App-only SOCKS5 / HTTP прокси** | Встроенный локальный loopback HTTP `CONNECT`-мост (`src/proxy_bridge.rs`) с поддержкой **SOCKS5** (удалённый DNS RFC 1928 + авторизация RFC 1929 — например, Cloudflare WARP в режиме `warp-cli mode proxy` на `127.0.0.1:40000`) и аутентифицированных HTTP-прокси только для этого приложения. |
| **Встроенный Liquid Karaoke** | Синхронизированные тексты песен (**User Edits → Local Files → LRCLIB → NetEase Cloud Music YRC/LRC → Unison TTML → Custom LRCLIB**) со строгим подбором по длительности (±5 с), приоритетом полного пословного тайминга (`start+end`) и более точного совпадения длительности, переключением между найденными источниками, фильтрацией начальных и хвостовых технических строк, плавной непрерывной подсветкой, сдвигом **-0.5s / Reset / +0.5s** на трек, редактором таймингов (**Tap-to-Sync**, Undo/Redo, экспорт TTML/ELRC/LRC) и точным FPS-пейсером. |
| **Liquid Glass и менеджер тем** | GPU-шейдеры подложки обложки (OpenGL), темы **Original / Dark / Stage / OLED (`#000000`) / Light**, единая 8px-сетка стеклянных карточек, настраиваемые RGB-схемы с живым предпросмотром и импорт/экспорт цветовых схем `color.ini`. |
| **Discord Rich Presence** | Нативная интеграция через локальный IPC (без сторонних крейтов и процессов): статус `Listening to ...` с обложкой альбома, таймингами прогресса, кнопкой **Open in Spotify**, переключателем в настройках и поддержкой собственного Application ID. |
| **Анонимная телеметрия и диагностика** | Нативный клиент Sentry Envelope поверх `reqwest` (без новых крейтов) для анонимных краш-репортов и категорий ошибок (SNI, Soloist, автообновление) со строгой очисткой PII/токенов, переключателем в **Настройки → Диагностика и телеметрия** и кнопками **Сообщить об ошибке на GitHub** / **Скопировать диагностику**. |

---

## Быстрый старт (Windows x64)

### 1. Установка (рекомендуется) или портативная версия
1. Открой раздел [**Releases**](https://github.com/bagrat261/spotifast-liquid/releases) и в последней сборке скачай установщик с окончанием `-x86_64-pc-windows-msvc-setup.exe`.
   - Устанавливается в `%LOCALAPPDATA%\Programs\Spotifast Liquid` **без прав администратора**.
   - Создаёт ярлыки меню «Пуск» и рабочего стола (`Spotifast Liquid`, `Spotifast Liquid (Direct or Proxy)`, `Spotifast Liquid (Check SNI)`).
   - Поддерживает **автоматические обновления прямо внутри приложения** из `bagrat261/spotifast-liquid` (включая pre-release сборки) с проверкой Ed25519-подписи (`checksums.txt.sig`).
2. **Альтернатива (портативный ZIP):** в том же релизе скачай архив с окончанием `-x86_64-pc-windows-msvc.zip`, распакуй весь архив в отдельную папку и запусти `Start-Soloist.cmd` для запуска с SNI. Основной EXE автоматически использует SNI, если рядом находится `sni-proxies.txt`.
3. Дополнительные библиотеки и рантаймы не требуются — бинарник использует только встроенные системные DLL Windows.

### 2. Запуск без VPN и WARP (SNI-режим)
После установки открой ярлык **Spotifast Liquid** (в меню «Пуск» или на рабочем столе). Он запускает:
```bat
spotifast.exe --sni-list "%LOCALAPPDATA%\Programs\Spotifast Liquid\sni-proxies.txt"
```
Основной Windows EXE сам читает `sni-proxies.txt` рядом с собой. В локальной Cargo-сборке без этого файла укажи путь явно.

Для работы без SNI запускай `spotifast.exe --no-sni` или используй ярлык **Spotifast Liquid (Direct or Proxy)**, созданный новым установщиком. Для проверки адресов есть ярлык **Spotifast Liquid (Check SNI)** (`Check-SNI.cmd`).

Приложение автоматически проверит список кандидатов из `sni-proxies.txt`, отсеет геоблокированные адреса и выберет самый быстрый рабочий SNI-маршрут.

### 3. Первый вход в Spotify (OAuth)
1. Как и в оригинальном Spotifast, для Web API нужен личный **Client ID** (создаётся за 2 минуты, требуется Spotify Premium):
   - Открой [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) → **Create app**.
   - Укажи Redirect URI: `http://127.0.0.1:8989/login` и отметь **Web API**.
   - Скопируй **Client ID** в окно входа Spotifast Liquid и нажми **Sign in with Spotify**.
2. **Важный нюанс про первый вход:** страница подтверждения входа открывается в твоём обычном системном браузере, который использует собственную сеть (а не SNI-маршрут Spotifast).
   - Если в браузере без VPN открывается `why-not-available`, пройди вход **один раз** в браузере с VPN/прокси (либо скопируй ссылку авторизации в браузер с доступом).
   - После успешного входа токены обновляются уже внутри Spotifast Liquid через SNI — если выбранный маршрут доступен. Сам Soloist использует собственное сетевое подключение.

### 4. Настройка плеера Spotify Soloist и доступа к библиотеке
1. После входа в мастере настройки выбери **Spotify Soloist** (официальный плеер Spotify) или встроенный плеер и следуй подсказкам на экране.
2. При использовании **Spotify Soloist** в **Настройки -> Spotify Soloist -> Доступ Spotify** можно авторизовать сессию библиотеки, чтобы видеть Blends, `Твои топ-миксы`, активность друзей и радио. Если нужен строгий режим без `librespot`, передай флаг `--no-librespot`. Автообновление сохраняет флаг текущего сеанса.

### 5. Портативный режим
Файл `spotifast-portable.txt` рядом с `spotifast.exe` включает портативный режим: все настройки, кэш и данные хранятся в папке `spotifast-data\` рядом с программой. Если хочешь использовать стандартный профиль Windows (`%APPDATA%\paolino\spotifast`), просто удали `spotifast-portable.txt`.

---

### Тексты и Liquid Stage

В Theme Manager доступны Liquid Stage A (классический вид), Liquid Stage B (динамический фон всего окна) и Stage A + B (вариант B только на полном экране). В Stage буквы подсвечиваются по очереди внутри заданных источником интервалов слов или слогов. Время отдельных букв рассчитывается приблизительно. При построчной разметке сохраняется подсветка строк.

Двойной клик по обложке текущей песни открывает караоке на весь экран. Одиночный клик по обложке в плеере открывает альбом.

В Windows откройте **Настройки → Глобальные горячие клавиши** и нажмите **Назначить** у предыдущего или следующего трека. Нажмите, например, **Ctrl+Alt+←** или **Ctrl+Alt+→**. **Esc** отменяет ввод, **Снять** освобождает сочетание. По умолчанию клавиши не назначены. Пока Spotifast запущен, сочетания действуют и в других приложениях. Некоторые игры могут перехватывать ввод.

Если текст не появился, Liquid Karaoke показывает результат поиска. **Повторить поиск** запускает новую проверку источников. В меню **Выбрать источник** виден тип синхронизации доступных вариантов. Ручной выбор и сдвиг запоминаются для конкретной версии трека. Тайминги слов и слогов берутся из самого текста. Караоке и редактор сверяются с позицией плеера. Сдвиг текста не меняет позицию воспроизведения. При близкой длительности и одинаковом типе синхронизации автоматический поиск отдаёт предпочтение источнику с более полной разметкой строк и границ слов. Быстрые слова подсвечиваются непрерывно, на протяжных видна отдельная подсветка букв. Если у последнего слова нет метки окончания, караоке учитывает темп соседних слов и начало следующей строки. Для версий с явной пометкой «Instrumental» автоматический поиск текста отключён. Импорт и локальные файлы остаются доступны. При сбившихся метках LRCLIB караоке может использовать ритм точного повтора фразы в той же песне и сглаживать группы слишком коротких слов. Эти оценки применяются только при воспроизведении. Редактор и экспорт используют исходную разметку. Если источник прислал только время строки, подсветка работает по строкам.

В узком окне Liquid Stage отдаёт больше места тексту. На полном экране нижняя капсула возвращается при движении мыши и остаётся видимой, пока указатель над ней или одно из её полей в фокусе.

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
```

---

## Телеметрия, приватность и баг-репорты

В pre-release / beta сборках по умолчанию включена анонимная телеметрия стабильности (**Настройки → Диагностика и телеметрия → Отправлять анонимные отчёты о сбоях и ошибках**; отключается в один клик, а при отключении локальный `pending_crash.json` немедленно удаляется без единого HTTP-запроса).

Обычный запуск приложения не создаёт событие в Sentry.

- **Что отправляется:** очищенные стектрейсы паник, версия Spotifast Liquid, ОС и архитектура, режимы (`sni_mode`, `soloist_only`, `liquid_glass`, `discord_rpc`), категории ошибок SNI / Soloist / автообновления и случайный анонимный `install_id` (UUID v4).
- **Что НИКОГДА не отправляется:** OAuth-токены, `Client ID`, `sp_dc`, cookie, имя или ID аккаунта Spotify, названия треков/артистов/плейлистов, email, имена пользователей ОС (`C:\Users\[user]`, `/home/[user]`, `/Users/[user]`) и логины/пароли прокси.
- **1-клик отчёт в GitHub Issues:** кнопки **Сообщить об ошибке на GitHub** (открывает предзаполненный Issue с безопасной длиной URL ≤ 1950 символов) и **Скопировать диагностику** формируют тот же строго очищенный Markdown-блок с версией, ОС, GPU/VRAM, статусом SNI и последней ошибкой/крашем.
- **DSN только на этапе сборки:** в исходном коде нет захардкоженных ключей Sentry (`option_env!("SPOTIFAST_SENTRY_DSN")`); локальные сборки без переменной работают без единого запроса к Sentry.

---

## Сборка из исходников

Требуется Rust (`rust-version = 1.98`, edition `2024`).

```sh
# Быстрая сборка без MilkDrop (C++/CMake) и без нативного аудио-адаптера Soloist (воспроизведение Soloist работает полностью)
cargo build --release --no-default-features

# Запуск целевых тестов сетевого моста, SNI-режима и блокировки librespot
cargo test --no-default-features --features demo --test experimental_sni_mode
cargo test --no-default-features --features demo --test network_proxy_without_vpn
cargo test --no-default-features --features demo --lib sni::
```

Подробная документация:
- [`docs/_reference/how-it-connects.md`](docs/_reference/how-it-connects.md) — архитектура подключений, прокси, SNI и Soloist

---

## Благодарности и использованные проекты

Spotifast Liquid строится на работе замечательных открытых проектов:

- [**crmne/spotifast**](https://github.com/crmne/spotifast) (MIT) — оригинальный нативный клиент Spotifast, на базе которого создан этот форк. Все права авторов апстрима сохранены в [`LICENSE`](LICENSE).
- [**deyaros/station-mini-spotify**](https://github.com/deyaros/station-mini-spotify) (MIT) и [**Horohi/soloist-station-lite**](https://github.com/Horohi/soloist-station-lite) — вдохновение для разделения сетевого маршрута Spotify Web API и воспроизведения Soloist, а также подхода с выборочным SNI-подбором IP (реализовано с нуля на Rust со штатной проверкой TLS через `rustls`, без копирования исходного кода).
- [**Spotify Soloist**](https://spotifast.rocks/soloist/) — официальный плеер Spotify.
- [**Cloudflare WARP**](https://developers.cloudflare.com/warp-client/) — поддерживаемый локальный SOCKS5-прокси (`warp-cli mode proxy`) как альтернатива SNI.
- [**LRCLIB**](https://lrclib.net), [**NetEase Cloud Music**](https://music.163.com) и опциональный [**Unison**](https://unison.betterlyrics.org) дают тайминги текстов без передачи токенов Spotify. LRCLIB использует Lyricsfile, если запись содержит тайминги слов. Включить Unison можно в **Liquid Karaoke → Automatic Lyrics Providers & Sync Priority**. Для поиска он получает название трека, артиста, альбом и длительность. Рядом с текстом отображаются ссылки на Unison и автора синхронизации.
- [**egui**](https://www.egui.rs) и [**fastframe**](https://fastframe.dev) — нативный GUI и системная интеграция на Rust.
- [**librespot**](https://github.com/librespot-org/librespot) — присутствует в базовом апстриме Spotifast для встроенного плеера и доступа к библиотеке (при желании отключается флагом `--no-librespot`).
- [**Inter**](https://rsms.me/inter/) (OFL) и [**Lucide**](https://lucide.dev) (ISC) — шрифт и иконки.

Spotifast Liquid является независимым проектом и не связан со Spotify AB. Spotify — торговая марка Spotify AB.
Распространяется под лицензией [MIT](LICENSE).
