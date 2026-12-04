<p align="center">
  <img src="docs/banner.png" alt="aobs" width="820">
</p>

<p align="center">
  <b>Прячет выбранные окна от демонстрации экрана.</b><br>
  Ты работаешь как обычно — зрители в Discord, Zoom, Teams или OBS видят анимированную завесу.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%2B-0078D4?logo=windows&logoColor=white" alt="Windows 10+">
  <img src="https://img.shields.io/badge/Rust-stable-CE422B?logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/license-MIT-8A5CF6" alt="MIT">
</p>

<p align="center">
  <img src="docs/popup.png" alt="Меню в трее" height="300">
  &nbsp;
  <img src="docs/settings.png" alt="Настройки" height="300">
  &nbsp;
  <img src="docs/veil.jpg" alt="Завеса" height="300">
</p>

## Возможности

- 🫥 **Завеса вместо окна** — на стриме туман, у тебя окно как есть. Свои скриншоты видят его как обычно.
- 💤 **Сам знает, когда работать** — просыпается, когда идёт звонок или запущен OBS. В остальное время почти не тратит CPU и GPU.
- 👁️ **Чёлка над окном** — одним кликом показать конкретное окно зрителям и спрятать обратно.
- 🧩 **Без дыр** — закрывает меню и попапы приложений, превью на панели задач и сетку Alt+Tab.
- 🖥️ **Несколько мониторов** — завеса на весь экран и плавный переход курсора между мониторами с учётом их реального размера.
- 🔊 **Звук Teams в Discord** — выводит звук Teams в демонстрацию через VB-CABLE.
- ⚡ **Режим производительности** — чёрная завеса без анимации для слабых машин.

<p align="center"><img src="docs/notch.png" alt="Чёлка над скрытым окном" width="520"></p>

## Как это работает

Над каждым скрытым окном aobs ставит два прозрачных для кликов слоя:

```
  ┌ зеркало ─ живая копия окна (DWM), исключена из захвата  → видишь ты
  ├ завеса ─── анимированный туман                         → видят зрители
  └ окно ──── настоящее приложение, получает все клики
```

Захват экрана не видит зеркало и находит завесу. Само приложение aobs не трогает.

## Установка

Одна команда в PowerShell:

```powershell
irm https://raw.githubusercontent.com/monsterkokoko/aobs/main/install.ps1 | iex
```

Скачает последний релиз в `%LOCALAPPDATA%\Programs\aobs`, добавит в меню «Пуск» и запустит. Повторный запуск обновляет. Либо возьми `aobs.exe` из [Releases](../../releases) вручную.

Иконка появится в трее, по клику откроется меню.

Настройки хранятся в `%APPDATA%\aobs\config.json`.

## Сборка

```powershell
cargo build --release
```

Нужен Rust stable и Windows 10 2004+. Exe окажется в `target\release\aobs.exe`.

Демо эффекта завесы отдельно: `cargo run -p aobs-spoiler --example demo`.

## Благодарности

[VB-CABLE](https://vb-audio.com/Cable/) от VB-Audio Software (donationware) — входит в сборку для функции звука Teams, как разрешает [их лицензия](https://vb-audio.com/Services/licensing.htm).

## Лицензия

[MIT](LICENSE)
