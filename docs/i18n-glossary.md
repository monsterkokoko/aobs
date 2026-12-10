# aobs i18n glossary (ru → en-US, uk-UA)

Source language: Russian. Targets: English (en-US), Ukrainian (uk-UA). Sources are marked [S1]–[S14] and listed at the end.

## Style rules

**Voice and register**
- The Russian UI uses informal «ты» (нажми, выбери, перезагрузи ПК). Ukrainian uses informal **«ти»** too (натисни, вибери, перезавантаж ПК). Windows uk-UA uses «ви» [S1][S4]. We keep «ти» so the tone matches the source. English uses the plain imperative ("Press a key").
- The app speaks in the first person and its past tense is masculine: «Открыл установщик», «вернул как было», «Ставлю драйвер», «Сплю — жду звонка». In Ukrainian keep the masculine form («Відкрив інсталятор», «повернув як було», «Встановлюю драйвер», «Сплю — чекаю дзвінка»). In English drop the subject ("Opened the installer", "Installing the driver…", "Asleep, waiting for a call").
- Agents are also masculine: «закончил» → «завершив»; «пишет» → «пише».
- A description is one short sentence with only what's needed. Don't use «будь ласка» or "please" [S1]. Turn questions into short fragments: «Точно удалить?» → «Справді видалити?» / "Delete it?" [S1].
- Don't use calques from Russian: увімкнути/вимкнути (not включити/виключити), налаштування (not настройки), за замовчуванням, наступний, вибрати, по колу (not по кругу), зберегти у файл.

**Capitalization**
- en: sentence case for everything, including titles, buttons, toggles and menu items ("Start with Windows", "Polling rate"), as in Windows and the Microsoft Writing Style Guide [S8]. Product names keep their own case: Teams, Discord, VB-CABLE, Claude Code, Codex, G HUB, AULA F75.
- The section headers in the source are literal ALL CAPS («ЗАВЕСА НА МОНИТОРАХ»). Keep them ALL CAPS in en and uk.
- uk: capitalize only the first word, plus proper names. Don't capitalize after a colon in labels.

**Quotes, dashes and separators**
- ru/uk: «ялинки», with „лапки“ for a quote inside a quote. Microsoft software uses straight quotes [S1], but we keep «» to match the source. en: "double quotes".
- Clause dash: ru/uk use a spaced em dash « — » («Выключено — всё видно» → «Вимкнено — усе видно»). en: use a colon or comma where natural ("Off: everything visible"). Keep " — " only where the string pairs a label with a status and a colon would read badly.
- Ranges use an en dash with no spaces in all three languages: F13–F24. A minus sign is U+2212: «−2 півтони».
- Keep « · » (middle dot) and «…» (one character) exactly as they are. Arrows (→ ↓ ↑) stay as they are.
- Key combos have no spaces: Ctrl+Shift+S, Alt+Tab. The source «Ctrl + колесо» becomes "Ctrl+wheel" / «Ctrl+коліщатко». Key names stay in Latin (Ctrl, Shift, Alt, Win, Esc, Enter, Tab). Space bar: "Space" / «Пробіл».
- uk у/в, і/й alternation follows Microsoft's rule: «у» after a consonant and at the start of a string, «в» after a vowel [S1]. Fixed forms are «вбудований», «вставити» and «вхід» [S1].

**Numbers and units** (use a no-break space between the number and the unit)

| ru | en | uk | note |
|---|---|---|---|
| 0,5 мм | 0.5 mm | 0,5 мм | Decimal comma in ru/uk, point in en |
| 1000 Гц / 1 кГц | 1000 Hz / 1 kHz | 1000 Гц / 1 кГц | Microsoft spacing and capitalization of Hz/kHz [S8] |
| 10 мс / 10 с | 10 ms / 10 s | 10 мс / 10 с | uk abbreviates «секунда» as «с» [S1] |
| 2,4 МБ/с · 310 КБ/с · ГБ | 2.4 MB/s · 310 KB/s · GB | 2,4 МБ/с · 310 КБ/с · ГБ | КБ/МБ/ГБ per [S1] |
| 71 °C | 71 °C | 71 °C | Keep the space before the degree sign, as in the source |
| 40% | 40% | 40% | No space before %, as in the source and Windows battery readouts |
| 1920 × 1080 | 1920 × 1080 | 1920 × 1080 | Spaced × [S8] |
| 16 000 DPI | 16,000 DPI | 16 000 DPI | Thousands: no-break space in ru/uk, comma in en [S8] |

**Plural forms.** ru and uk both have one/few/many/other (CLDR). en has one/other. Don't copy the Russian genitive singular into the uk "few" slot:

| ru (1 / 2 / 5) | uk (1 / 2 / 5 / 1,5) | en (1 / 2) |
|---|---|---|
| окно / окна / окон | вікно / вікна / вікон / вікна | window / windows |
| монитор / монитора / мониторов | монітор / **монітори** / моніторів / монітора | monitor / monitors |
| значок / значка / значков | значок / **значки** / значків / значка | icon / icons |
| нажатие / нажатия / нажатий | натискання / натискання / натискань / натискання | press / presses |
| правило / правила / правил | правило / правила / правил / правила | rule / rules |
| полутон / полутона / полутонов | півтон / **півтони** / півтонів / **півтону** | semitone / semitones |
| гарнитура / гарнитуры / гарнитур | гарнітура / гарнітури / гарнітур / гарнітури | headset / headsets |

For a fraction, uk uses the "other" form (genitive singular): «+1,5 півтону». en: "+1.5 semitones".

**Keyboard picture.** The key art (devart.rs) shows the Russian ЙЦУКЕН letters, including Ё, Ъ, Ы and Э. uk needs the Ukrainian (Enhanced) letters instead: Ы→І, Э→Є, Ъ→Ї, Ё→ʼ (apostrophe), and Ґ on the `\` key. en shows no Cyrillic letters.

## Terms

| RU | EN | UK | note/source |
|---|---|---|---|
| **App and Windows** | | | |
| aobs | aobs | aobs | Always lowercase. uk: «в aobs», «з aobs» |
| приложение / программа | app | програма | Windows uk-UA renders "application, app, program" as «програма» [S1][S2][S4]. Avoid «додаток», which in uk means "add-on/appendix". «застосунок» is correct but isn't what Windows shows |
| Приложения (раздел) | Apps | Програми | [S4] |
| Добавить приложение / Убрать приложение | Add app / Remove app | Додати програму / Прибрати програму | |
| Настройки (aobs) | Settings | Налаштування | aobs's own window |
| Параметры (Windows) | Settings | Параметри | The Windows Settings app [S4]. Also «Найти в параметрах» → «Знайти в параметрах» |
| Параметры звука | Sound settings | Параметри звуку | [S3] |
| трей / в трее | tray / in the tray | трей / у треї | Windows uk «системний трей» [S2]. Locative «у треї» |
| Меню в трее | Tray menu | Меню в треї | |
| Значок (в трее) | Icon / Tray icon | Значок / Значок у треї | Windows uses «піктограма» and «значок» [S2]. We use the shorter «значок» |
| Закрепить (в трее) | Pin (to tray) | Закріпити (у треї) | «Закріпити на панелі завдань» [S2]. README: "pinned to the tray menu" |
| Закреплённые / ЗАКРЕПЛЕНО | Pinned | Закріплені / ЗАКРІПЛЕНО | |
| Всё уже закреплено / Ничего не закреплено | Everything is pinned / Nothing pinned | Усе вже закріплено / Нічого не закріплено | |
| булавка | pin | шпилька | The pin glyph that marks a tray-menu row |
| переключатель | toggle | перемикач | |
| Таскбар | Taskbar | Таскбар | **User's decision:** never «Панель задач»/«Панель завдань». uk declension: таскбара, на таскбарі |
| Пуск / меню «Пуск» | Start | Пуск / меню «Пуск» | [S5] |
| Поиск (Windows) | Search | Пошук | [S4] |
| Представление задач | Task view | Перегляд завдань | Windows uk name [S5] |
| Рабочий стол | Desktop | Робочий стіл | [S5] |
| Свернуть всё | Minimize all | Згорнути все | |
| Развёрнутое окно | Maximized window | Розгорнуте вікно | |
| explorer.exe · папки и диалоги файлов | explorer.exe · folders and file dialogs | explorer.exe · папки й діалоги файлів | |
| Запуск с Windows | Start with Windows | Запускати з Windows | |
| автозапуск | startup | автозапуск | |
| Выйти из aobs | Quit aobs | Вийти з aobs | |
| права администратора / админ | administrator rights / admin | права адміністратора | Spell it out in uk |
| Перезагрузи ПК | Restart your PC | Перезавантаж ПК | Windows en uses "Restart". uk per [S3] |
| драйвер / аудиодрайвер | driver / audio driver | драйвер / аудіодрайвер | [S3] |
| Установить / Установка… | Install / Installing… | Встановити / Встановлення… | Windows mostly says «інсталювати» but also «установити» [S3]. «встановити» is the natural word and what mainstream apps use |
| установщик | installer | інсталятор | |
| Удалить (драйвер) | Uninstall | Видалити | [S3] |
| Установка отменена | Installation canceled | Встановлення скасовано | en-US spells it "canceled" |
| config.json | config.json | config.json | |
| **Fixed UI verbs and statuses** | | | |
| Сохранить | Save | Зберегти | |
| Сбросить | Reset | Скинути | |
| Удалить / Точно удалить? | Delete / Delete it? | Видалити / Справді видалити? | Fragment form [S1] |
| Отмена / Отменить | Cancel | Скасувати | |
| Готово | Done | Готово | |
| Добавить | Add | Додати | |
| Переименовать | Rename | Перейменувати | |
| Закрыть | Close | Закрити | |
| Выбрать | Choose | Вибрати | |
| Вернуть | Restore | Повернути | Use "Undo" when it reverts an action |
| Убрать | Remove | Прибрати | Use «Видалити» only for a permanent delete |
| Обновить | Refresh | Оновити | |
| Импорт / Экспорт | Import / Export | Імпорт / Експорт | |
| Копировать / Вырезать / Вставить | Copy / Cut / Paste | Копіювати / Вирізати / Вставити | |
| Отменить / вернуть | Undo / redo | Скасувати / повторити | |
| Назад / Вперёд | Back / Forward | Назад / Вперед | |
| Включить / Выключить | Turn on / Turn off | Увімкнути / Вимкнути | «увімкнути або вимкнути» [S4] |
| Включено / Выключено | On / Off | Увімкнено / Вимкнено | |
| Отключить / Отключена | Disable / Disabled | Вимкнути / Вимкнено | |
| Подключено / Не подключено | Connected / Not connected | Підключено / Не підключено | Match the gender of the noun: підключена (миша) |
| Не в сети | Offline | Не в мережі | For a device that is asleep or turned off |
| Не установлен | Not installed | Не встановлено | |
| Работает / Не запущено | Running / Not running | Працює / Не запущено | |
| Проверяю… | Checking… | Перевіряю… | App speaks in the first person |
| Нет данных | No data | Немає даних | |
| Как в Windows / По умолчанию в Windows | Same as Windows / Windows default | Як у Windows / За замовчуванням у Windows | No comma after «За замовчуванням» [S1] |
| авто | auto | авто | |
| **Hiding windows** | | | |
| завеса | veil | завіса | README: "veil" |
| Скрытие окон | Window hiding | Приховування вікон | |
| демонстрация (экрана), демка (разг.) | screen sharing / screen share | демонстрація (екрана) | Teams uk uses «спільний доступ» / «спільний перегляд екрана» [S6]. «демонстрація екрана» mirrors RU and is the everyday term. Don't render «демка» as slang |
| Скрывать на демонстрации | Hide on screen share | Ховати на демонстрації | |
| Скрыто / Видно на демонстрации | Hidden / Visible on screen share | Приховано / Видно на демонстрації | |
| Возможности демки | Screen share extras | Можливості демонстрації | |
| зрители | viewers | глядачі | Teams uses «учасники» for meeting attendees [S6]. Here the people are watching a stream |
| звонок | call | дзвінок | Teams says «виклик» [S6]. «дзвінок» is the everyday word (Telegram, Viber) |
| стрим | stream | стрим | 2019 spelling «стрим» (и after р before a consonant). «трансляція» works in longer text |
| челка | notch | виріз | Ukrainian tech media say «виріз» for the MacBook / iPhone notch [S13]. Not «чубчик»: nobody says it. «челка» is Russian. README: "notch" |
| Челка над скрытыми окнами | Notch over hidden windows | Виріз над прихованими вікнами | |
| Сделать челку тонкой полоской / Полоска | Make the notch a thin strip / Strip | Зробити виріз тонкою смужкою / Смужка | |
| глазик | eye | око | README: "look for the eye in the tray" |
| островок (всплывашка профиля/заряда) | island | острівець | README: "pop-up island" |
| Режим производительности | Performance mode | Режим продуктивності | README |
| Исключения / Не считать окнами | Exceptions / Don't count as windows | Винятки / Не вважати вікнами | |
| Alt+Tab без превью / сетка превью | Alt+Tab without previews / preview grid | Alt+Tab без мініатюр / сітка мініатюр | |
| **Audio and Teams relay** | | | |
| Звук | Sound | Звук | |
| Громкость / Громче / Тише | Volume / Volume up / Volume down | Гучність / Гучніше / Тихіше | «гучність» [S3] |
| Без звука | Muted | Без звуку | Verb "mute" → «вимкнути звук» [S3] |
| Динамик | Speaker | Динамік | [S3] |
| Наушники | Headphones | Навушники | [S3] |
| гарнитура | headset | гарнітура | |
| Микрофон | Microphone | Мікрофон | [S3] |
| устройство вывода / Слушать в | output device / Listen on | пристрій виводу / Слухати в | «пристрій виводу звуку» [S3] |
| Выбранное устройство | Selected device | Вибраний пристрій | |
| Звук из всех источников | Sound from all sources | Звук з усіх джерел | |
| кабель (VB-CABLE) | cable | кабель | Device names such as «CABLE Input» stay in English |
| Звук Teams / Настройка Teams | Teams audio / Teams setup | Звук Teams / Налаштування Teams | README: "Teams audio" |
| **Microphone effects** | | | |
| Эффекты микрофона | Microphone effects | Ефекти мікрофона | README |
| Шумодав | Noise suppression | Поглинання шуму | Выбор пользователя; Teams uk пишет «придушення фонового шуму» [S7]. Discord EN: "Noise Suppression" |
| Войсченджер | Voice changer | Зміна голосу | |
| Голос / Свой голос | Voice / Your own voice | Голос / Власний голос | |
| тон, высота голоса | pitch | висота голосу | Use «тон» when space is short |
| полутон | semitone | півтон | Written as one word: пів+noun. Plurals: see the table above |
| Великан / Бурундук / Ребёнок / Женщина / Мужчина | Giant / Chipmunk / Child / Woman / Man | Велетень / Бурундук / Дитина / Жінка / Чоловік | README: "from giant to chipmunk" |
| Плохая связь / Глюки связи | Bad connection / Connection glitches | Поганий зв'язок / Збої зв'язку | README: "bad connection" |
| Послушать себя | Listen to yourself | Слухати себе | README |
| задержка | latency | затримка | «Быстро · 10 мс» → "Fast · 10 ms" / «Швидко · 10 мс» |
| Качество | Quality | Якість | |
| Сила | Strength | Сила | |
| эффект встроится в микрофон | the effect installs into the microphone | ефект вбудується в мікрофон | The effect is an APO. Don't name it in the UI |
| **Devices (keyboard, mouse, headset)** | | | |
| Девайсы / Устройства | Devices | Пристрої | Windows uk name [S4]. Don't use the slang «девайси» |
| Девайс (fallback name) | Device | Пристрій | |
| Клавиатура / Мышь | Keyboard / Mouse | Клавіатура / Миша | |
| Клавиша / Кнопка | Key / Button | Клавіша / Кнопка | Microsoft: refer to a key as «клавіша» [S1] |
| Левая / Правая кнопка | Left / Right button | Ліва / Права кнопка | |
| Боковая «вперёд» / «назад» | Side button "Forward" / "Back" | Бічна «вперед» / «назад» | |
| Колесо | Scroll wheel | Коліщатко | |
| Прокрутка | Scrolling | Прокручування | |
| Масштаб | Zoom | Масштаб | |
| Крутилка | Knob | Регулятор | README: "volume knob". Windows uk: «регулятор гучності» [S3]. Colloquial alternative: «крутилка» |
| Поворот / Нажатие крутилки | Knob turn / Knob press | Поворот / Натискання регулятора | |
| медиаклавиши | media keys | медіаклавіші | Written as one word with «медіа-» (2019 orthography) |
| Сочетание клавиш | Keyboard shortcut | Сполучення клавіш | [S1][S5]. Hotkey: «гаряча клавіша» |
| Назначить кнопку / НАЗНАЧЕНО | Assign a button / Assigned | Призначити кнопку / ПРИЗНАЧЕНО | G HUB: "Assignments" [S9]. Remap → «перепризначити» |
| Макрос / Записать макрос… | Macro / Record macro… | Макрос / Записати макрос… | [S9] |
| Повтор | Repeat | Повтор | |
| Нажатие (n нажатий) | press (n presses) | натискання (n натискань) | |
| DPI | DPI | DPI | Never translate |
| Уровни DPI | DPI levels | Рівні DPI | G HUB: "DPI levels" [S9] |
| Сдвиг DPI | DPI shift | Зсув DPI | G HUB: "DPI Shift (sniper)" [S9]. Razer: "Sensitivity Clutch" [S12] |
| DPI по кругу | Cycle DPI | DPI по колу | |
| Чувствительность | Sensitivity | Чутливість | [S9] |
| Частота опроса | Polling rate | Частота опитування | Razer: "polling rate" [S12]. Logitech and the README say "report rate" [S11]. RU says «опрос», and the app also covers AULA, so use the vendor-neutral term. The README should follow |
| (встроенная) память / Сохранять в мышь | onboard memory / Save to mouse | вбудована пам'ять / Зберігати в пам'яті миші | Logitech: "On-Board Memory" [S10]. uk [S14] |
| Подсветка | Backlight | Підсвічування | README: "backlight". «підсвічування» is the standard form; «підсвітка» is colloquial |
| Эффект подсветки / Яркость | Backlight effect / Brightness | Ефект підсвічування / Яскравість | |
| Волна / Дыхание / Ровный свет | Wave / Breathing / Static | Хвиля / Дихання / Рівне світло | Effect names |
| Рябь / Вспышка от нажатия | Ripple / Flash on press | Брижі / Спалах від натискання | |
| Заряд / заряжается | Battery / charging | Заряд / заряджається | |
| Заряд на исходе / Уведомить о заряде | Battery low / Low battery alert | Низький заряд / Сповіщати про заряд | «сповіщення» [S4] |
| Экономия заряда | Battery saver | Економія заряду | The Windows feature. Windows 11 now calls it "Energy saver" / «Енергозбереження» |
| **Profiles** | | | |
| Профиль / Профили | Profile / Profiles | Профіль / Профілі | |
| Профиль по приложению | Per-app profile | Профіль за програмою | README: "by the app in focus" |
| впереди (окно впереди) | in focus | активне (вікно активне) | |
| Следующий профиль / по очереди | Next profile / in turn | Наступний профіль / по черзі | |
| Во всех профилях | In all profiles | У всіх профілях | |
| Показ (как видно смену профиля) | Indicator | Індикація | |
| Основной / Игры / Стримы / Работа | Main / Games / Streams / Work | Основний / Ігри / Стрими / Робота | Preset profile names |
| Сохранить / Загрузить профили (файл) | Save / Load profiles (file) | Зберегти / Завантажити профілі (файл) | |
| **Monitors** | | | |
| Монитор / экран | Monitor / screen | Монітор / екран | Genitive «екрана» [S1] |
| Основной монитор / Сделать основным | Main display / Make main | Основний монітор / Зробити основним | Windows en: "main display" |
| Экран ноутбука | Laptop screen | Екран ноутбука | |
| Линейки / деления | Rulers / tick marks | Лінійки / поділки | README: "Millimetre rulers", but en-US spelling is "millimeter" |
| Упор между экранами | Edge stop | Упор між екранами | README |
| Ровный переход курсора | Smooth cursor crossing | Рівний перехід курсора | README: "the cursor crosses…" |
| Расположить экраны в Windows | Arrange displays in Windows | Розташувати екрани у Windows | |
| **Taskbar looks** | | | |
| Оформление / Своё оформление | Look / Custom look | Оформлення / Власне оформлення | README: "looks". «свой» → «власний» when it means "custom" |
| Прозрачная / Размытие / Акрил / Сплошная / Обычная | Clear / Blur / Acrylic / Opaque / Normal | Прозора / Розмиття / Акрил / Суцільна / Звичайна | README list |
| Тонкая граница таскбара | Thin taskbar border | Тонка межа таскбара | |
| **Sensors** | | | |
| Датчики | Sensors | Датчики | |
| Процессор / Видеокарта | CPU / GPU | Процесор / Відеокарта | Short labels. en uses the abbreviations |
| Память / Диск / Сеть | Memory / Disk / Network | Пам'ять / Диск / Мережа | RAM in the sensors list |
| Нагрузка / Температура | Load / Temperature | Навантаження / Температура | |
| Очистить память / Освобождено | Free up memory / Freed | Очистити пам'ять / Звільнено | The memory sensor's button. Windows Storage Sense says "free up space" |
| **Agent notch** | | | |
| ИИ-агенты / Агенты | AI agents / Agents | ШІ-агенти / Агенти | ШІ = штучний інтелект. Joined with a hyphen |
| челка агентов | agent notch | виріз агентів | |
| Показывать, пока работают | Show while they work | Показувати, поки працюють | The switch that keeps a working agent in the tab |
| Разрешить / Нет | Allow / Deny | Дозволити / Відхилити | RU «Нет». If the RU button changes to «Отклонить», all three line up |
| просит разрешения | asks for permission | просить дозволу | |
| Вопрос | Question | Питання | |
| ждёт ответа в окне | waiting for a reply in its window | чекає відповіді у вікні | |
| закончил / пишет | finished / writing | завершив / пише | |
| Сворачивать через | Collapse after | Згортати через | |

## Sources

- [S1] Microsoft Ukrainian Localization Style Guide: https://download.microsoft.com/download/6/4/a/64a8b98e-e69f-47c9-96dd-f8bc55c176c6/ukr-ukr-StyleGuide.pdf
- [S2] Microsoft Support (uk-UA), taskbar / system tray: https://support.microsoft.com/uk-UA/windows/customize-the-taskbar-notification-area-e159e8d2-9ac5-b2bd-61c5-bb63c1d437c3
- [S3] Microsoft Support (uk-UA), sound problems: https://support.microsoft.com/uk-UA/windows/fix-sound-or-audio-problems-in-windows-73025246-b61c-40fb-671a-2535c7cd56c8
- [S4] Microsoft Support (uk-UA), Windows Settings: https://support.microsoft.com/uk-UA/Windows/Experience/exploring-windows-settings
- [S5] Microsoft Support (uk-UA), multiple desktops: https://support.microsoft.com/uk-UA/Windows/Experience/configure-multiple-desktops-in-windows
- [S6] Microsoft Support (uk-UA), presenting in Teams: https://support.microsoft.com/uk-ua/office/презентація-вмісту-в-нарадах-microsoft-teams-fcc2bf59-aecd-4481-8f99-ce55dd836ce8
- [S7] Microsoft Support (uk-UA), Teams AI audio: https://support.microsoft.com/uk-ua/teams/troubleshooting/how-microsoft-teams-uses-ai-to-enhance-audio-and-video-in-meetings
- [S8] Microsoft Writing Style Guide, units of measure: https://learn.microsoft.com/en-us/style-guide/a-z-word-list-term-collections/term-collections/units-of-measure-terms ; capitalization: https://learn.microsoft.com/en-us/style-guide/capitalization
- [S9] Logitech G HUB FAQ (Sensitivity (DPI), DPI Shift, Assignments, Macros): https://support.logi.com/hc/articles/4461144061975-Logitech-G-HUB-FAQs
- [S10] Logitech, On-Board Memory mode: https://support.logi.com/hc/en-ca/articles/6505257646743-Enable-On-Board-Memory-mode-on-your-gaming-mouse-with-Logitech-G-HUB
- [S11] Logitech, report rate: https://support.logi.com/hc/articles/22766568765719
- [S12] Razer Support (polling rate, on-board memory, Sensitivity Clutch): https://mysupport.razer.com/app/answers/detail/a_id/5419/kw/onboard%20memory ; https://mysupport.razer.com/app/answers/detail/a_id/3743
- [S13] «виріз» for the notch: mezha.ua https://mezha.ua/2021/12/19/macbook-pro-notchmeister-app-store/ ; itc.ua https://itc.ua/ua/novini/apple-macbook-pro-2026-roku-pozbavytsya-golovnoyi-vady-ekrana-insajder/
- [S14] uk retail and reviews: «частота опитування» https://e-katalog.pl/list/267/pr-54494/ ; «вбудована пам'ять» https://mezha.ua/articles/dosvid-logitech-g502-x-plus/
