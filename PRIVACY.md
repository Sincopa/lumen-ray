# Privacy Policy — Lumen

**Effective Date:** December 13, 2026  
**Repository:** [https://github.com/Sincopa/lumen-ray](https://github.com/Sincopa/lumen-ray)

*[Читать на русском языке](#политика-конфиденциальности--lumen)*

Lumen is an open-source VPN client. Lumen **does not** operate its own backend servers, analytics, telemetry, crash-reporting, or advertising services. All user configuration is stored locally on your device, and network requests are made only to the VPN/subscription servers you configure and to public update/connectivity endpoints described below.

---

## 1. Data Stored Locally on Your Device

Lumen stores the following data locally on your device so the application can function:

- **VPN Subscription URLs and Access Keys:** Subscription links, raw keys/URIs, and subscription metadata (name, last update timestamp, and optional traffic/expiration counters returned by your provider).
- **Servers and Profiles:** Server addresses, ports, protocols, and authentication parameters parsed from your subscriptions or added manually, along with your selected server/subscription.
- **Routing Rules and Settings:** Domain, GeoSite, GeoIP, and application routing rules, routing mode, DNS settings, ping/latency settings, and general application preferences.
- **Selected Applications List:** Lists of applications you add to per-application routing rules or to the Windows Kill Switch (including application identifiers/paths, origins, and Kill Switch options such as blocked countries).
- **Hardware / Device Identifier (HWID):** The derived device identifier generated as described in Section 2.
- **Local Diagnostic Logs:** Operational logs written to your local application log directory (`Lumen.log`). Core traffic logs exclude `[info]`, `[debug]`, and per-connection `accepted`/`rejected` entries, recording only categorized error/warning summaries.

### Local Storage Security
- Application configuration (`repository.dpapi` and `repository.previous.dpapi`) and the device identifier (`identity.dpapi`) are encrypted at rest using your operating system's native secret protection:
  - **Windows:** Windows DPAPI (`CryptProtectData`)
  - **macOS:** macOS Keychain + AES-256-GCM
  - **Android:** Android Keystore + AES-256-GCM
- On Windows, Kill Switch guard state is stored in a directory protected by privileged access control lists (ACLs).

---

## 2. Device Identifier (HWID) Generation

To support subscription providers that enforce device limits or display connected devices in their dashboards, Lumen generates a pseudonymous device identifier (`HWID`):

1. **Seed Source:**
   - **Windows:** Reads `MachineGuid` from `HKLM\SOFTWARE\Microsoft\Cryptography`.
   - **macOS:** Reads `IOPlatformUUID` via `/usr/sbin/ioreg`.
   - **Fallback:** If the system identifier is unavailable, Lumen generates a random UUID v4 installation seed.
2. **One-Way Hashing:** Lumen computes a salted SHA-256 hash (`lumen-ray-device-identity-v1` + seed), truncates it to 32 hexadecimal characters, and prepends a platform prefix (`win-` or `mac-`).
3. **No Raw Identifier Exposure:** The raw `MachineGuid` or `IOPlatformUUID` is **never** stored by Lumen or transmitted over the network—only the derived one-way hash is persisted (encrypted in `identity.dpapi`) and sent.

---

## 3. Data Sent to Third-Party Subscription Servers

When you add or refresh a subscription URL (`http://` or `https://`), Lumen sends an HTTP `GET` request to that URL (either directly or through your active proxy, depending on your settings).

- **On every request (including redirects):**
  - `User-Agent`: `Lumen/<app_version>/<device_os>/<build_id>` (build and OS family metadata only; does not contain HWID).
- **Only to the initial subscription URL's origin** (these headers are **not** sent to different origins if the server redirects):
  - `x-hwid`: Your derived device identifier (e.g., `win-...` or `mac-...`).
  - `x-device-os`: Operating system family (`Windows`, `macOS`, or `Android`).
  - `x-ver-os`: Operating system version (e.g., `Major.Minor.Build` on Windows; `kern.osproductversion` on macOS).
  - `x-device-model` *(optional)*: Sent only when a valid, non-generic device model is available (from `HKLM\HARDWARE\DESCRIPTION\System\BIOS` `SystemManufacturer` / `SystemProductName` / `BaseBoardProduct` on Windows, filtering out generic placeholders such as `"To Be Filled"` or `"Default String"`, or `hw.model` on macOS).

**Why this is sent:** Subscription providers use these headers to enforce device limits, manage active slots, and return client-compatible configurations. Lumen has no control over how third-party VPN or subscription providers process this data; please review the privacy policy of your chosen provider.

---

## 4. Other Network Connections

Lumen only initiates additional network connections for core functionality and user-requested updates:

- **VPN & Direct Traffic:** Network traffic is routed via `Xray-core` to your configured VPN servers or directly, strictly according to your routing rules and DNS configuration.
- **Connectivity, Latency & Geo Checks:** Periodic or user-initiated checks to your configured ping URL (default `http://www.google.com/generate_204`), `https://cp.cloudflare.com/generate_204`, `https://latency.discord.media/rtc`, `https://api.ipify.org`, `https://icanhazip.com`, `https://1.1.1.1/cdn-cgi/trace`, and `https://www.cloudflare.com/cdn-cgi/trace` to measure server latency, verify VPN health, and check IP/country for the Kill Switch.
- **Updates (HTTPS):**
  - **Lumen application updates:** `https://github.com/Sincopa/lumen-ray/releases/latest/download/latest.json` (cryptographically signed).
  - **Xray-core updates:** `https://api.github.com/repos/XTLS/Xray-core` and GitHub Releases (SHA-256 verified).
  - **GeoIP / GeoSite rule databases:** `https://api.github.com/repos/runetfreedom/russia-v2ray-rules-dat` (SHA-256 verified).

---

## 5. Data Retention and Deletion

- **In-App Controls:** You can remove any subscription, server, routing rule, or Kill Switch application entry at any time inside Lumen.
- **Complete Removal:** Uninstalling Lumen and removing its local application data and log directories permanently deletes all locally stored encrypted data (`repository.dpapi`, `identity.dpapi`) and logs.

---

## 6. Contact

If you have questions about this Privacy Policy or Lumen's data handling, please open an issue in the repository:  
[https://github.com/Sincopa/lumen-ray/issues](https://github.com/Sincopa/lumen-ray/issues)

---

# Политика конфиденциальности — Lumen

**Дата вступления в силу:** 13 декабря 2026 г.  
**Репозиторий:** [https://github.com/Sincopa/lumen-ray](https://github.com/Sincopa/lumen-ray)

Lumen — VPN-клиент с открытым исходным кодом. Lumen **не** использует собственные серверы, телеметрию, аналитику, сбор отчётов о сбоях или рекламные трекеры. Все настройки пользователя хранятся локально на устройстве, а сетевые запросы выполняются только к указанным вами VPN- и серверам подписок, а также к публичным сервисам проверки доступности и обновлений, описанным ниже.

---

## 1. Данные, хранящиеся локально на устройстве

Для работы приложения Lumen сохраняет на вашем устройстве следующие данные:

- **Ссылки на VPN-подписки и ключи доступа:** URL-адреса подписок, ключи/URI и метаданные подписки (название, время обновления, а также сведения о трафике и сроке действия, возвращаемые провайдером).
- **Серверы и профили:** адреса серверов, порты, протоколы и параметры подключения, полученные из подписок или добавленные вручную, а также выбранный сервер и подписка.
- **Правила маршрутизации и настройки:** правила для доменов, категорий GeoSite/GeoIP и приложений, режим маршрутизации, настройки DNS, параметры проверки задержки и общие настройки приложения.
- **Список выбранных приложений:** приложения, добавленные пользователем в правила маршрутизации или в список Kill Switch для Windows (идентификаторы/пути приложений, источники и параметры Kill Switch, включая список блокируемых стран).
- **Идентификатор устройства (HWID):** производный идентификатор устройства, формируемый как описано в разделе 2.
- **Локальные журналы работы:** технические логи в локальной папке журналов приложения (`Lumen.log`). Журналы ядра исключают сообщения уровня `[info]`, `[debug]` и записи о конкретных соединениях (`accepted`/`rejected`), фиксируя только обобщённые категории ошибок и предупреждений.

### Защита локального хранилища
- Конфигурация приложения (`repository.dpapi` и резервная копия `repository.previous.dpapi`) и идентификатор устройства (`identity.dpapi`) хранятся в зашифрованном виде с использованием средств защиты ОС:
  - **Windows:** Windows DPAPI (`CryptProtectData`)
  - **macOS:** связка ключей macOS Keychain + AES-256-GCM
  - **Android:** Android Keystore + AES-256-GCM
- На Windows состояние защиты Kill Switch хранится в каталоге, защищённом привилегированными списками контроля доступа (ACL).

---

## 2. Формирование идентификатора устройства (HWID)

Для работы с VPN-провайдерами, которые ограничивают число устройств на подписку или отображают список устройств в личном кабинете, Lumen формирует псевдонимный идентификатор устройства (`HWID`):

1. **Источник для генерации:**
   - **Windows:** считывается `MachineGuid` из `HKLM\SOFTWARE\Microsoft\Cryptography`.
   - **macOS:** считывается `IOPlatformUUID` через `/usr/sbin/ioreg`.
   - **Резервный вариант:** если системный идентификатор недоступен, генерируется случайный UUID v4.
2. **Одностороннее хэширование:** Lumen вычисляет хэш SHA-256 с солью (`lumen-ray-device-identity-v1` + исходное значение), берёт первые 32 шестнадцатеричных символа и добавляет префикс платформы (`win-` или `mac-`).
3. **Отсутствие передачи исходного ID:** исходные значения `MachineGuid` и `IOPlatformUUID` **никогда** не сохраняются и не передаются по сети — хранится (в зашифрованном виде в `identity.dpapi`) и передаётся только односторонний хэш.

---

## 3. Данные, передаваемые серверам подписок

При добавлении или обновлении ссылки на подписку (`http://` или `https://`) Lumen отправляет HTTP-запрос `GET` на указанный адрес (напрямую или через активный прокси в зависимости от настроек).

- **При каждом запросе (включая редиректы):**
  - `User-Agent`: `Lumen/<версия_приложения>/<ОС>/<build_id>` (только сведения о сборке и семействе ОС; не содержит HWID).
- **Только на исходный origin ссылки подписки** (при перенаправлении на другой домен/origin эти заголовки **не** передаются):
  - `x-hwid`: сформированный идентификатор устройства (`win-...` или `mac-...`).
  - `x-device-os`: семейство операционной системы (`Windows`, `macOS` или `Android`).
  - `x-ver-os`: версия ОС (на Windows — `Major.Minor.Build` из `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`; на macOS — `kern.osproductversion`).
  - `x-device-model` *(опционально)*: передаётся только при наличии корректной модели устройства (на Windows — из `HKLM\HARDWARE\DESCRIPTION\System\BIOS` `SystemManufacturer` / `SystemProductName` / `BaseBoardProduct` с фильтрацией шаблонных заглушек вроде `"To Be Filled"` или `"Default String"`; на macOS — `hw.model`).

**Цель передачи:** провайдеры подписок используют эти заголовки для учёта лимита устройств и выдачи совместимой конфигурации. Lumen не контролирует обработку этих данных сторонними VPN-сервисами — ознакомьтесь с политикой конфиденциальности выбранного вами провайдера.

---

## 4. Прочие сетевые соединения

Lumen устанавливает сетевые соединения только для выполнения своих основных функций и загрузки обновлений:

- **VPN- и прямой трафик:** маршрутизируется через `Xray-core` на настроенные вами VPN-серверы или напрямую согласно вашим правилам маршрутизации и настройкам DNS.
- **Проверка задержки, доступности и геолокации:** запросы к настроенному URL проверки пинга (по умолчанию `http://www.google.com/generate_204`), `https://cp.cloudflare.com/generate_204`, `https://latency.discord.media/rtc`, `https://api.ipify.org`, `https://icanhazip.com`, `https://1.1.1.1/cdn-cgi/trace` и `https://www.cloudflare.com/cdn-cgi/trace` для измерения задержки серверов, проверки состояния VPN и проверки IP/страны в Kill Switch.
- **Обновления (HTTPS):**
  - **Обновления Lumen:** `https://github.com/Sincopa/lumen-ray/releases/latest/download/latest.json` (с проверкой цифровой подписи).
  - **Обновления Xray-core:** `https://api.github.com/repos/XTLS/Xray-core` и GitHub Releases (с проверкой SHA-256).
  - **Базы правил GeoIP / GeoSite:** `https://api.github.com/repos/runetfreedom/russia-v2ray-rules-dat` (с проверкой SHA-256).

---

## 5. Хранение и удаление данных

- **Управление в приложении:** вы можете в любой момент удалить подписки, серверы, правила маршрутизации и список приложений Kill Switch в интерфейсе Lumen.
- **Полное удаление:** удаление приложения и очистка его локальных каталогов данных и журналов полностью удаляют все локально сохранённые зашифрованные файлы (`repository.dpapi`, `identity.dpapi`) и логи.

---

## 6. Контакты

По вопросам, связанным с настоящей Политикой конфиденциальности или обработкой данных в Lumen, вы можете создать обращение в репозитории:  
[https://github.com/Sincopa/lumen-ray/issues](https://github.com/Sincopa/lumen-ray/issues)
