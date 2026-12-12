<h1 align="center">
  <img src="src-tauri/icons/128x128.png" width="72" alt="" /><br />
  Lumen
</h1>

<p align="center">
  VPN-клиент для тех, у кого уже есть подписка или ключ.<br />
  Открывайте YouTube через VPN, а сайты банка и магазинов — напрямую.
</p>

<p align="center">
  <a href="https://github.com/Sincopa/lumen-ray/releases/latest/download/Lumen-Ray-Setup.exe"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/windows-dark.svg" /><img src="docs/media/windows.svg" width="196" alt="Скачать для Windows x64 (.exe)" /></picture></a>
  <a href="https://github.com/Sincopa/lumen-ray/releases/latest/download/Lumen_universal.dmg"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/macos-dark.svg" /><img src="docs/media/macos.svg" width="196" alt="Скачать для macOS 13 и новее (.dmg)" /></picture></a>
  <a href="https://github.com/Sincopa/lumen-ray/releases/latest/download/Lumen-universal.apk"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/android-dark.svg" /><img src="docs/media/android.svg" width="196" alt="Скачать для Android 8 и новее (.apk)" /></picture></a>
</p>

<p align="center">
  <a href="https://github.com/Sincopa/lumen-ray/releases/latest/download/Lumen-Ray-Portable.zip">Windows без установки</a> ·
  <a href="https://github.com/Sincopa/lumen-ray/releases/latest/download/Lumen-arm64.apk">Android ARM64</a>
</p>

<p align="center">
  <a href="docs/media/lumen.mp4?raw=true"><img src="docs/media/lumen.webp" width="840" alt="Как меняется улыбка Lumen при подключении, как добавить подписку и выбрать сервер" /></a>
</p>

## Как подключиться

1. Скопируйте ссылку или ключ у своего VPN-сервиса. Подписка в Lumen не входит.
2. Откройте **Подписки**, нажмите **+** и вставьте ссылку или ключ. Нажмите на галочку.
3. Выберите сервер и нажмите на улыбку на главном экране. Когда фон посветлеет и появится таймер, вы подключены.

## Что удобно в Lumen

- **Реальный пинг через VPN.** Обычный пинг показывает задержку до сервера. Lumen проверяет, как быстро через этот сервер отвечает сайт, и показывает лучший результат в миллисекундах.
- **Пресеты.** В разделе «Правила» выберите «Российские ресурсы напрямую», чтобы открывать российские сайты без VPN. Вводить адреса по одному не придётся.
- **Свой сервер для каждого сайта.** Например, YouTube можно открывать через Финляндию, а Twitch — через Швецию. Lumen сам выберет нужный сервер при переходе на сайт.
- **Kill Switch на Windows.** Можно запретить отдельным программам выходить в интернет без VPN. Например, запустите Claude Code, откройте **Настройки → Сеть → Kill switch** и добавьте его в список. Защита работает даже после закрытия Lumen.

<p align="center">
  <a href="docs/screenshots/home.png"><img src="docs/screenshots/home.png" width="23%" alt="До подключения" /></a>
  <a href="docs/screenshots/connected.png"><img src="docs/screenshots/connected.png" width="23%" alt="VPN подключён, идёт отсчёт времени" /></a>
  <a href="docs/screenshots/servers.png"><img src="docs/screenshots/servers.png" width="23%" alt="Серверы и задержка" /></a>
  <a href="docs/screenshots/rules.png"><img src="docs/screenshots/rules.png" width="23%" alt="Правила для сайтов" /></a>
</p>

<details>
<summary><b>Ещё скриншоты — подписки и настройки</b></summary>

<p align="center">
  <a href="docs/screenshots/empty.png"><img src="docs/screenshots/empty.png" width="23%" alt="Кнопка добавления первой подписки" /></a>
  <a href="docs/screenshots/subscriptions.png"><img src="docs/screenshots/subscriptions.png" width="23%" alt="Срок действия подписки" /></a>
  <a href="docs/screenshots/settings.png"><img src="docs/screenshots/settings.png" width="23%" alt="Внешний вид и автозапуск" /></a>
  <a href="docs/screenshots/settings-network.png"><img src="docs/screenshots/settings-network.png" width="23%" alt="Настройки сети и Kill switch" /></a>
</p>

</details>

<details>
<summary><b>Установка на Windows, Mac и Android</b></summary>

**Windows.** Запустите установщик или распакуйте ZIP целиком и откройте `Lumen.exe`. Если игра или другая программа игнорирует системный прокси, выберите **Настройки → Сеть → Режим работы → TUN**.

**macOS.** Откройте DMG и перетащите Lumen в «Программы». Одна версия подходит для Intel и Apple Silicon. Пока Lumen работает только с приложениями, которые используют системный прокси.

**Android.** Откройте APK и подтвердите установку. При первом подключении разрешите Lumen создать VPN-соединение. Для быстрого доступа добавьте Lumen в шторку быстрых настроек.

</details>

---

**Что-то не работает?** [Расскажите, что случилось](https://github.com/Sincopa/lumen-ray/issues/new). Укажите версии Lumen и системы. Не публикуйте ключ или ссылку на подписку.
