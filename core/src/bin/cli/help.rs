//! Справка jview-cli: список команд (без параметров), подробно по команде
//! (`jview-cli help КОМАНДА`, `jview-cli КОМАНДА --help`) и полная (`--help`).

use jview_core::tr;

pub struct Cmd {
    pub name: &'static str,
    /// Сколько обязательных аргументов после имени команды.
    pub required: usize,
    usage: String,
    about: String,
    details: String,
    examples: &'static [&'static str],
}

pub fn commands() -> Vec<Cmd> {
    vec![
        Cmd {
            name: "info",
            required: 1,
            usage: tr!("info ФАЙЛ", "info ФАЙЛ", "info FILE"),
            about: tr!(
                "Відкрити файл і показати відомості: розмір, формат, кодування, кількість значень, глибину, помилки.",
                "Открыть файл и показать сведения: размер, формат, кодировку, число значений, глубину, ошибки.",
                "Open a file and show what it is: size, format, encoding, number of values, depth, errors."
            ),
            details: tr!(
                "Формат визначається сам: JSON, NDJSON/JSONL, XML, YAML, TOML, JSON5/JSONC, CSV/TSV, сторінка HTML, а також .gz і .zip.\nЯкщо в JSON є помилки, JView пробує їх виправити й показує список: рядок, позиція, що виправлено.\nЯкщо виправити не вдалося — показує рядок і позицію помилки та текст навколо з позначкою ^.\nКод виходу: 0 — відкрито (навіть з помилкою), 1 — не вдалося відкрити.",
                "Формат определяется сам: JSON, NDJSON/JSONL, XML, YAML, TOML, JSON5/JSONC, CSV/TSV, страница HTML, а также .gz и .zip.\nЕсли в JSON есть ошибки, JView пробует их исправить и показывает список: строка, позиция, что исправлено.\nЕсли исправить не удалось — показывает строку и позицию ошибки и текст вокруг с отметкой ^.\nКод выхода: 0 — открыт (даже с ошибкой), 1 — не удалось открыть.",
                "The format is detected automatically: JSON, NDJSON/JSONL, XML, YAML, TOML, JSON5/JSONC, CSV/TSV, an HTML page, and also .gz and .zip.\nIf the JSON has errors, JView tries to repair them and lists them: line, column, what was fixed.\nIf it can't be repaired, it shows the line and column of the error and the text around it marked with ^.\nExit code: 0 — opened (even with an error), 1 — could not open."
            ),
            examples: &["jview-cli info big.json", "jview-cli info dump.json.gz", "jview-cli info archive.zip --entry data/users.json", "jview-cli info old.json --enc windows-1251"],
        },
        Cmd {
            name: "ls",
            required: 1,
            usage: tr!("ls ФАЙЛ [ШЛЯХ] [З_ЯКОГО] [СКІЛЬКИ]", "ls ФАЙЛ [ПУТЬ] [С_КАКОГО] [СКОЛЬКО]", "ls FILE [PATH] [FROM] [COUNT]"),
            about: tr!(
                "Показати вміст: дочірні елементи кореня або елемента за шляхом.",
                "Показать содержимое: дочерние элементы корня или элемента по пути.",
                "List contents: the children of the root or of the element at PATH."
            ),
            details: tr!(
                "ШЛЯХ — номери елементів через /, рахуючи з 0: 0/5/2 — у першому значенні шостий елемент, у ньому третій.\n  «-» або порожньо — корінь. Якщо шлях веде до простого значення — воно друкується повністю.\nЗ_ЯКОГО — з якого елемента почати (типово 0), СКІЛЬКИ — скільки показати (типово 20).\nТак можна гортати масиви з мільйонами елементів: ls ФАЙЛ 0/1 1000000 20.",
                "ПУТЬ — номера элементов через /, считая с 0: 0/5/2 — в первом значении шестой элемент, в нём третий.\n  «-» или пусто — корень. Если путь ведёт к простому значению — оно печатается целиком.\nС_КАКОГО — с какого элемента начать (по умолчанию 0), СКОЛЬКО — сколько показать (по умолчанию 20).\nТак можно листать массивы из миллионов элементов: ls ФАЙЛ 0/1 1000000 20.",
                "PATH — element numbers separated by /, counting from 0: 0/5/2 — in the first value, the 6th element, and in it the 3rd.\n  “-” or empty — the root. If the path leads to a simple value, it is printed in full.\nFROM — where to start (default 0), COUNT — how many to show (default 20).\nThis way you can page through arrays with millions of items: ls FILE 0/1 1000000 20."
            ),
            examples: &["jview-cli ls data.json", "jview-cli ls data.json 0/1", "jview-cli ls data.json 0/1 5000 10", "jview-cli ls data.json - 0 100"],
        },
        Cmd {
            name: "find",
            required: 2,
            usage: tr!(
                "find ФАЙЛ ТЕКСТ [-c] [-r] [-w] [--keys|--values|--query] [--max N]",
                "find ФАЙЛ ТЕКСТ [-c] [-r] [-w] [--keys|--values|--query] [--max N]",
                "find FILE TEXT [-c] [-r] [-w] [--keys|--values|--query] [--max N]"
            ),
            about: tr!(
                "Знайти текст, регулярний вираз або виконати запит JSONPath; друкує кількість і перші 10 збігів зі шляхами.",
                "Найти текст, регулярное выражение или выполнить запрос JSONPath; печатает количество и первые 10 совпадений с путями.",
                "Find text or a regular expression, or run a JSONPath query; prints the count and the first 10 hits with their paths."
            ),
            details: tr!(
                "-c — з урахуванням регістру (типово регістр не важливий)\n-r — ТЕКСТ є регулярним виразом (синтаксис Rust regex)\n-w — лише ціле слово\n--keys — шукати лише в ключах (в XML — в іменах елементів і атрибутів)\n--values — шукати лише в значеннях\n--query (-q) — ТЕКСТ є запитом JSONPath (для XML — XPath), наприклад $.users[*].name або $..price\n--max N — зупинитися після N збігів (типово 10000)",
                "-c — с учётом регистра (по умолчанию регистр не важен)\n-r — ТЕКСТ является регулярным выражением (синтаксис Rust regex)\n-w — только целое слово\n--keys — искать только в ключах (в XML — в именах элементов и атрибутов)\n--values — искать только в значениях\n--query (-q) — ТЕКСТ является запросом JSONPath (для XML — XPath), например $.users[*].name или $..price\n--max N — остановиться после N совпадений (по умолчанию 10000)",
                "-c — case-sensitive (by default case is ignored)\n-r — TEXT is a regular expression (Rust regex syntax)\n-w — whole words only\n--keys — search only in keys (in XML — element and attribute names)\n--values — search only in values\n--query (-q) — TEXT is a JSONPath query (XPath for XML), e.g. $.users[*].name or $..price\n--max N — stop after N hits (default 10000)"
            ),
            examples: &[
                "jview-cli find data.json Kyiv",
                "jview-cli find data.json \"^\\d{3}-\\d{4}$\" -r --values",
                "jview-cli find data.json id -w --keys --max 100",
                "jview-cli find data.json \"$.users[?(@.age > 30)].name\" --query",
            ],
        },
        Cmd {
            name: "replace",
            required: 4,
            usage: tr!(
                "replace ФАЙЛ ВИХІД ТЕКСТ ЗАМІНА [-c] [-r] [-w] [--keys|--values]",
                "replace ФАЙЛ ВЫХОД ТЕКСТ ЗАМЕНА [-c] [-r] [-w] [--keys|--values]",
                "replace FILE OUT TEXT REPLACEMENT [-c] [-r] [-w] [--keys|--values]"
            ),
            about: tr!(
                "Замінити текст у ключах і рядкових значеннях і записати результат у новий файл.",
                "Заменить текст в ключах и строковых значениях и записать результат в новый файл.",
                "Replace text in keys and string values and write the result to a new file."
            ),
            details: tr!(
                "Вихідний файл не змінюється. Числа, true/false/null і розмітка не чіпаються; лапки і \\ в заміні екрануються самі.\n-c, -r, -w, --keys, --values — як у find.\nЗ -r у ЗАМІНІ можна посилатися на групи: $1, ${{name}}.\nВ XML заміна йде в тексті, значеннях атрибутів і CDATA.",
                "Исходный файл не меняется. Числа, true/false/null и разметка не трогаются; кавычки и \\ в замене экранируются сами.\n-c, -r, -w, --keys, --values — как в find.\nС -r в ЗАМЕНЕ можно ссылаться на группы: $1, ${{name}}.\nВ XML замена идёт в тексте, значениях атрибутов и CDATA.",
                "The original file is not changed. Numbers, true/false/null and markup are left alone; quotes and \\ in the replacement are escaped automatically.\n-c, -r, -w, --keys, --values — as in find.\nWith -r the REPLACEMENT can refer to groups: $1, ${{name}}.\nIn XML, text, attribute values and CDATA are replaced."
            ),
            examples: &["jview-cli replace data.json fixed.json http:// https://", "jview-cli replace data.json out.json \"(\\d+)-(\\d+)\" \"$2-$1\" -r --values"],
        },
        Cmd {
            name: "save",
            required: 2,
            usage: tr!(
                "save ФАЙЛ ВИХІД [pretty|min|asis|yaml|xml|json] [ШЛЯХ]",
                "save ФАЙЛ ВЫХОД [pretty|min|asis|yaml|xml|json] [ПУТЬ]",
                "save FILE OUT [pretty|min|asis|yaml|xml|json] [PATH]"
            ),
            about: tr!(
                "Зберегти весь документ або одну гілку: з відступами, стиснуто, як є або в іншому форматі.",
                "Сохранить весь документ или одну ветку: с отступами, сжато, как есть или в другом формате.",
                "Save the whole document or one branch: indented, minified, as is, or in another format."
            ),
            details: tr!(
                "pretty — з відступами (типово), min — в один рядок без пробілів, asis — байт у байт як у файлі,\nyaml / xml / json — перетворити (XML → JSON: атрибути стають @ім'я, текст — #text).\nШЛЯХ — як у ls: зберегти лише цю гілку.\nЯкщо файл був YAML/TOML/CSV/HTML або в ньому виправлено помилки — зберігається показаний JSON (так можна отримати виправлену копію).",
                "pretty — с отступами (по умолчанию), min — в одну строку без пробелов, asis — байт в байт как в файле,\nyaml / xml / json — преобразовать (XML → JSON: атрибуты становятся @имя, текст — #text).\nПУТЬ — как в ls: сохранить только эту ветку.\nЕсли файл был YAML/TOML/CSV/HTML или в нём исправлены ошибки — сохраняется показанный JSON (так можно получить исправленную копию).",
                "pretty — indented (default), min — one line without spaces, asis — byte for byte as in the file,\nyaml / xml / json — convert (XML → JSON: attributes become @name, text becomes #text).\nPATH — as in ls: save only this branch.\nIf the file was YAML/TOML/CSV/HTML or errors were repaired in it, the JSON shown is saved (this is how you get a repaired copy)."
            ),
            examples: &["jview-cli save min.json pretty.json", "jview-cli save data.json small.json min", "jview-cli save data.json users.json pretty 0/1", "jview-cli save broken.json repaired.json"],
        },
        Cmd {
            name: "convert",
            required: 2,
            usage: tr!("convert ФАЙЛ ВИХІД.yaml|.xml|.json [ШЛЯХ]", "convert ФАЙЛ ВЫХОД.yaml|.xml|.json [ПУТЬ]", "convert FILE OUT.yaml|.xml|.json [PATH]"),
            about: tr!(
                "Перетворити між форматами; формат результату — за розширенням ВИХОДУ.",
                "Преобразовать между форматами; формат результата — по расширению ВЫХОДА.",
                "Convert between formats; the output format is taken from the extension of OUT."
            ),
            details: tr!(
                "Вхід: JSON, XML, YAML, TOML, JSON5, CSV/TSV, HTML. Вихід: .json, .yaml/.yml, .xml.\nJSON ↔ YAML, XML ↔ JSON, CSV → JSON (перший рядок — заголовки, роздільник визначається сам).\nШЛЯХ — як у ls: перетворити лише цю гілку.",
                "Вход: JSON, XML, YAML, TOML, JSON5, CSV/TSV, HTML. Выход: .json, .yaml/.yml, .xml.\nJSON ↔ YAML, XML ↔ JSON, CSV → JSON (первая строка — заголовки, разделитель определяется сам).\nПУТЬ — как в ls: преобразовать только эту ветку.",
                "Input: JSON, XML, YAML, TOML, JSON5, CSV/TSV, HTML. Output: .json, .yaml/.yml, .xml.\nJSON ↔ YAML, XML ↔ JSON, CSV → JSON (the first row is the header, the separator is detected).\nPATH — as in ls: convert only this branch."
            ),
            examples: &["jview-cli convert config.yaml config.json", "jview-cli convert data.json data.yaml", "jview-cli convert feed.xml feed.json", "jview-cli convert table.csv table.json", "jview-cli convert page.html page.json"],
        },
        Cmd {
            name: "csv",
            required: 2,
            usage: tr!("csv ФАЙЛ ВИХІД.csv [ШЛЯХ] [--semicolon]", "csv ФАЙЛ ВЫХОД.csv [ПУТЬ] [--semicolon]", "csv FILE OUT.csv [PATH] [--semicolon]"),
            about: tr!(
                "Вивантажити масив об'єктів (таблицю) у CSV.",
                "Выгрузить массив объектов (таблицу) в CSV.",
                "Export an array of objects (a table) to CSV."
            ),
            details: tr!(
                "Без ШЛЯХУ береться головний масив документа. Стовпці — ключі об'єктів, вкладені значення записуються як JSON.\n--semicolon — роздільник «;» і BOM (для Excel з європейськими налаштуваннями).",
                "Без ПУТИ берётся главный массив документа. Столбцы — ключи объектов, вложенные значения записываются как JSON.\n--semicolon — разделитель «;» и BOM (для Excel с европейскими настройками).",
                "Without PATH the main array of the document is used. Columns are object keys; nested values are written as JSON.\n--semicolon — “;” separator and a BOM (for Excel with European settings)."
            ),
            examples: &["jview-cli csv users.json users.csv", "jview-cli csv data.json orders.csv 0/2 --semicolon"],
        },
        Cmd {
            name: "stats",
            required: 1,
            usage: tr!("stats ФАЙЛ", "stats ФАЙЛ", "stats FILE"),
            about: tr!(
                "Статистика: скільки об'єктів, масивів, рядків, чисел, найчастіші ключі, глибина, найбільші масиви.",
                "Статистика: сколько объектов, массивов, строк, чисел, самые частые ключи, глубина, самые большие массивы.",
                "Statistics: counts of objects, arrays, strings, numbers, most frequent keys, depth, largest arrays."
            ),
            details: String::new(),
            examples: &["jview-cli stats data.json"],
        },
        Cmd {
            name: "diff",
            required: 2,
            usage: tr!("diff ФАЙЛ1 ФАЙЛ2 [--max N]", "diff ФАЙЛ1 ФАЙЛ2 [--max N]", "diff FILE1 FILE2 [--max N]"),
            about: tr!(
                "Порівняти два файли за структурою: що додано (+), видалено (-), змінено (~), зі шляхами.",
                "Сравнить два файла по структуре: что добавлено (+), удалено (-), изменено (~), с путями.",
                "Compare two files by structure: what was added (+), removed (-), changed (~), with paths."
            ),
            details: tr!(
                "Порядок ключів і пробіли не важливі. --max N — показати не більше N відмінностей (типово 1000).\nКод виходу: 0 — однакові, 1 — є відмінності.",
                "Порядок ключей и пробелы не важны. --max N — показать не больше N различий (по умолчанию 1000).\nКод выхода: 0 — одинаковые, 1 — есть различия.",
                "Key order and whitespace don't matter. --max N — show at most N differences (default 1000).\nExit code: 0 — the same, 1 — there are differences."
            ),
            examples: &["jview-cli diff old.json new.json", "jview-cli diff a.yaml b.json --max 50"],
        },
        Cmd {
            name: "validate",
            required: 2,
            usage: tr!("validate ФАЙЛ СХЕМА [--max N]", "validate ФАЙЛ СХЕМА [--max N]", "validate FILE SCHEMA [--max N]"),
            about: tr!(
                "Перевірити файл за схемою: JSON Schema для JSON, XSD для XML.",
                "Проверить файл по схеме: JSON Schema для JSON, XSD для XML.",
                "Validate a file against a schema: JSON Schema for JSON, XSD for XML."
            ),
            details: tr!(
                "Друкує кожну проблему: шлях і що не так. --max N — не більше N проблем (типово 1000).\nКод виходу: 0 — усе гаразд, 1 — є проблеми, 2 — не вдалося прочитати схему.",
                "Печатает каждую проблему: путь и что не так. --max N — не больше N проблем (по умолчанию 1000).\nКод выхода: 0 — всё в порядке, 1 — есть проблемы, 2 — не удалось прочитать схему.",
                "Prints each problem: the path and what is wrong. --max N — at most N problems (default 1000).\nExit code: 0 — all good, 1 — there are problems, 2 — the schema could not be read."
            ),
            examples: &["jview-cli validate order.json order.schema.json", "jview-cli validate feed.xml feed.xsd --max 20"],
        },
        Cmd {
            name: "schema",
            required: 1,
            usage: tr!("schema ФАЙЛ [ВИХІД]", "schema ФАЙЛ [ВЫХОД]", "schema FILE [OUT]"),
            about: tr!(
                "Скласти схему за прикладом: JSON Schema для JSON, XSD для XML.",
                "Составить схему по образцу: JSON Schema для JSON, XSD для XML.",
                "Infer a schema from a sample: JSON Schema for JSON, XSD for XML."
            ),
            details: tr!("Без ВИХОДУ схема друкується на екран.", "Без ВЫХОДА схема печатается на экран.", "Without OUT the schema is printed to the screen."),
            examples: &["jview-cli schema sample.json", "jview-cli schema sample.json sample.schema.json"],
        },
        Cmd {
            name: "gen",
            required: 2,
            usage: tr!("gen ФАЙЛ МЕГАБАЙТ [records|tiny|ndjson|xml]", "gen ФАЙЛ МЕГАБАЙТ [records|tiny|ndjson|xml]", "gen FILE MEGABYTES [records|tiny|ndjson|xml]"),
            about: tr!(
                "Створити тестовий файл заданого розміру (для перевірки швидкості).",
                "Создать тестовый файл заданного размера (для проверки скорости).",
                "Generate a test file of the given size (for speed tests)."
            ),
            details: tr!(
                "records — JSON з масивом записів (типово), ndjson — запис на рядок, xml — XML, tiny — дрібні значення.",
                "records — JSON с массивом записей (по умолчанию), ndjson — запись на строку, xml — XML, tiny — мелкие значения.",
                "records — JSON with an array of records (default), ndjson — one record per line, xml — XML, tiny — small values."
            ),
            examples: &["jview-cli gen test.json 500", "jview-cli gen test.xml 100 xml"],
        },
        Cmd {
            name: "version",
            required: 0,
            usage: "version | --version | -V".to_string(),
            about: tr!("Показати версію.", "Показать версию.", "Show the version."),
            details: String::new(),
            examples: &[],
        },
        Cmd {
            name: "help",
            required: 0,
            usage: tr!("help [КОМАНДА] | --help | -h", "help [КОМАНДА] | --help | -h", "help [COMMAND] | --help | -h"),
            about: tr!(
                "Довідка: без команди — усі команди докладно, з командою — лише вона.",
                "Справка: без команды — все команды подробно, с командой — только она.",
                "Help: without a command — all commands in detail, with a command — just that one."
            ),
            details: String::new(),
            examples: &["jview-cli help find", "jview-cli find --help"],
        },
    ]
}

fn common() -> String {
    tr!(
        "Загальні параметри (для будь-якої команди, що відкриває файл):\n  --enc КОДУВАННЯ   відкрити в заданому кодуванні (windows-1251, koi8-r, utf-16le…), інакше визначається само\n  --entry ІМ'Я      який файл відкрити з архіву ZIP (якщо їх кілька)\n\nШЛЯХ — номери елементів через /, рахуючи з 0 (0/5/2); подивитися номери — команда ls.\nМова повідомлень: змінна JVIEW_LANG=uk|ru|en (або LANG).\nСлужбові повідомлення (час, швидкість) ідуть у stderr, результат — у stdout.",
        "Общие параметры (для любой команды, которая открывает файл):\n  --enc КОДИРОВКА   открыть в заданной кодировке (windows-1251, koi8-r, utf-16le…), иначе определяется сама\n  --entry ИМЯ       какой файл открыть из архива ZIP (если их несколько)\n\nПУТЬ — номера элементов через /, считая с 0 (0/5/2); посмотреть номера — команда ls.\nЯзык сообщений: переменная JVIEW_LANG=uk|ru|en (или LANG).\nСлужебные сообщения (время, скорость) идут в stderr, результат — в stdout.",
        "Common options (for any command that opens a file):\n  --enc ENCODING    open with the given encoding (windows-1251, koi8-r, utf-16le…), otherwise it is detected\n  --entry NAME      which file to open from a ZIP archive (if there are several)\n\nPATH — element numbers separated by /, counting from 0 (0/5/2); use ls to see the numbers.\nMessage language: JVIEW_LANG=uk|ru|en (or LANG).\nService messages (time, speed) go to stderr, results go to stdout."
    )
}

fn header() -> String {
    let ver = jview_core::version();
    tr!(
        "jview-cli {ver} — консольна утиліта JView: перегляд, пошук, перетворення і перевірка величезних файлів JSON, XML, YAML, TOML, CSV, HTML.",
        "jview-cli {ver} — консольная утилита JView: просмотр, поиск, преобразование и проверка огромных файлов JSON, XML, YAML, TOML, CSV, HTML.",
        "jview-cli {ver} — JView command-line tool: view, search, convert and check huge JSON, XML, YAML, TOML, CSV and HTML files."
    )
}

fn indent(s: &str, pad: &str) -> String {
    s.lines().map(|l| format!("{pad}{l}\n")).collect()
}

fn one(c: &Cmd) -> String {
    let mut s = format!("jview-cli {}\n{}", c.usage, indent(&c.about, "  "));
    if !c.details.is_empty() {
        s.push('\n');
        s.push_str(&indent(&c.details, "  "));
    }
    if !c.examples.is_empty() {
        s.push('\n');
        s.push_str(&tr!("  Приклади:\n", "  Примеры:\n", "  Examples:\n"));
        for e in c.examples {
            s.push_str(&format!("    {e}\n"));
        }
    }
    s
}

/// Без параметров: список команд с кратким описанием.
pub fn short() -> String {
    let mut s = format!("{}\n\n", header());
    s.push_str(&tr!("Команди:\n", "Команды:\n", "Commands:\n"));
    for c in commands() {
        s.push_str(&format!("  jview-cli {}\n{}", c.usage, indent(&c.about, "      ")));
    }
    s.push('\n');
    s.push_str(&common());
    s.push_str("\n\n");
    s.push_str(&tr!(
        "Докладно про команду, з прикладами: jview-cli help КОМАНДА (наприклад, jview-cli help find).\nУсе одразу: jview-cli --help\n",
        "Подробно о команде, с примерами: jview-cli help КОМАНДА (например, jview-cli help find).\nВсё сразу: jview-cli --help\n",
        "Details and examples for a command: jview-cli help COMMAND (e.g. jview-cli help find).\nEverything at once: jview-cli --help\n"
    ));
    s
}

/// Полная справка: все команды с параметрами и примерами.
pub fn full() -> String {
    let mut s = format!("{}\n\n", header());
    for c in commands() {
        s.push_str(&one(&c));
        s.push('\n');
    }
    s.push_str(&common());
    s.push('\n');
    s
}

/// Справка по одной команде (None — нет такой).
pub fn command(name: &str) -> Option<String> {
    commands().into_iter().find(|c| c.name == name).map(|c| format!("{}\n{}\n", one(&c), common()))
}

/// Аргументов не хватает — справка по команде и код выхода 2.
pub fn check_args(a: &[String]) {
    let Some(name) = a.get(1) else { return };
    let Some(c) = commands().into_iter().find(|c| c.name == name.as_str()) else { return };
    let positional = a.iter().skip(2).take_while(|x| !x.starts_with("--") || x.len() == 2).count();
    if a.iter().skip(2).any(|x| x == "--help" || x == "-h") {
        print!("{}", command(name).unwrap_or_default());
        std::process::exit(0);
    }
    if positional < c.required {
        let need = c.required;
        eprintln!("{}\n", tr!("Не вистачає аргументів (потрібно {need}).", "Не хватает аргументов (нужно {need}).", "Not enough arguments ({need} needed)."));
        eprint!("{}", command(name).unwrap_or_default());
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_command_documented() {
        let names: Vec<&str> = super::commands().iter().map(|c| c.name).collect();
        for n in ["info", "ls", "find", "replace", "save", "convert", "csv", "stats", "diff", "validate", "schema", "gen", "version", "help"] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(super::short().contains("jview-cli help"));
    }
}
