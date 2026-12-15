//! Консольная утилита для проверки ядра.
//!   jview-cli info FILE
//!   jview-cli ls FILE [ПУТЬ 0/5/2] [С_КАКОГО] [СКОЛЬКО]
//!   jview-cli find FILE ТЕКСТ [-i] [-r] [-w] [--keys|--values|--query] [--max N]
//!   jview-cli replace FILE OUT TEXT REPLACEMENT [-c] [-r] [-w] [--keys|--values]
//!   jview-cli diff FILE1 FILE2 [--max N]
//!   jview-cli validate FILE SCHEMA [--max N]
//!   jview-cli schema FILE [OUT]
//!   jview-cli gen FILE МЕГАБАЙТ [records|tiny|ndjson|xml]
//!   jview-cli save FILE ВЫХОД [pretty|min|asis|yaml|xml|json] [ПУТЬ 0/5/2]
//!   jview-cli convert FILE ВЫХОД.yaml|.xml|.json [ПУТЬ 0/5/2]
//!   jview-cli stats FILE
//!   jview-cli csv FILE ВЫХОД [ПУТЬ 0/5/2] [--semicolon]

use jview_core::*;
use jview_core::tr;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

fn rss_anon_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("RssAnon")).map(|l| l.to_string()))
        .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse::<f64>().ok()))
        .map_or(0.0, |kb| kb / 1024.0)
}

fn open(path: &str, enc: Option<String>) -> Document {
    let args: Vec<String> = std::env::args().collect();
    let zip_entry = args.iter().position(|s| s == "--entry").and_then(|i| args.get(i + 1).cloned());
    let t = Instant::now();
    let mut last = Phase::Detecting;
    let doc = Document::open(Path::new(path), &OpenOptions { encoding: enc, temp_dir: None, zip_entry }, &mut |p, d, tot| {
        if p != last {
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{}", tr!("  {last:?} завершено за {secs:.2} с", "  {last:?} закончено за {secs:.2} с", "  {last:?} done in {secs:.2} s"));
            last = p;
        }
        let _ = (d, tot);
        true
    })
    .unwrap_or_else(|e| {
        eprintln!("{}", tr!("помилка: {e}", "ошибка: {e}", "error: {e}"));
        if let OpenError::ChooseEntry(list) = &e {
            for n in list {
                eprintln!("  --entry {n}");
            }
        }
        std::process::exit(1)
    });
    let secs = t.elapsed().as_secs_f64();
    if let Some(p) = &doc.packed {
        eprintln!("{}", tr!("розпаковано: {p}", "распаковано: {p}", "unpacked: {p}"));
    }
    let (mbps, enc, src) = (doc.file_size as f64 / 1048576.0 / secs.max(1e-9), doc.encoding.encoding.name(), doc.encoding.source);
    let (idx_mb, mem) = (doc.index.memory_bytes() as f64 / 1048576.0, rss_anon_mb());
    eprintln!(
        "{}",
        tr!(
            "відкрито за {secs:.2} с ({mbps:.0} МБ/с), кодування {enc} ({src:?}), індекс {idx_mb:.1} МБ, пам'ять процесу {mem:.1} МБ",
            "открыт за {secs:.2} с ({mbps:.0} МБ/с), кодировка {enc} ({src:?}), индекс {idx_mb:.1} МБ, память процесса {mem:.1} МБ",
            "opened in {secs:.2} s ({mbps:.0} MB/s), encoding {enc} ({src:?}), index {idx_mb:.1} MB, process memory {mem:.1} MB"
        )
    );
    doc
}

fn print_children(v: &View, c: &ContainerInfo, from: u64, n: usize) {
    for ch in v.children(c, from, n) {
        let key = if v.idx.xml { String::new() } else { v.key_text(&ch).map(|k| format!("{k}: ")).unwrap_or_default() };
        println!("  [{}] {}{}", ch.index, key, v.preview(&ch, 80));
    }
}

fn main() {
    jview_core::i18n::set_lang(jview_core::i18n::detect_from_env());
    let a: Vec<String> = std::env::args().collect();
    let enc = a.iter().position(|s| s == "--enc").map(|i| a[i + 1].clone());
    match a.get(1).map(|s| s.as_str()) {
        Some("info") => {
            let doc = open(&a[2], enc);
            let ix = &doc.index;
            let (mb, roots, big, cps, depth) =
                (doc.file_size as f64 / 1048576.0, ix.root.child_count, ix.containers.len(), ix.checkpoints.len(), ix.max_depth);
            println!("{}", tr!("розмір: {mb:.1} МБ", "размер: {mb:.1} МБ", "size: {mb:.1} MB"));
            let fmt = doc.format_name();
            println!("{}", tr!("формат: {fmt}", "формат: {fmt}", "format: {fmt}"));
            println!("{}", tr!("значень верхнього рівня: {roots}", "значений верхнего уровня: {roots}", "top-level values: {roots}"));
            println!("{}", tr!("великих контейнерів: {big}, контрольних точок: {cps}", "больших контейнеров: {big}, контрольных точек: {cps}", "big containers: {big}, checkpoints: {cps}"));
            println!("{}", tr!("макс. глибина: {depth}", "макс. глубина: {depth}", "max depth: {depth}"));
            if !doc.repairs.is_empty() {
                let n = doc.repairs.len();
                println!(
                    "{}",
                    tr!(
                        "ВИПРАВЛЕНО помилок: {n} (показано виправлену копію, файл не змінено; зберегти її: jview-cli save ФАЙЛ НОВИЙ.json):",
                        "ИСПРАВЛЕНО ошибок: {n} (показана исправленная копия, файл не изменён; сохранить её: jview-cli save ФАЙЛ НОВЫЙ.json):",
                        "REPAIRED errors: {n} (a repaired copy is shown, the file is unchanged; save it: jview-cli save FILE NEW.json):"
                    )
                );
                print!("{}", doc.repairs_text(50));
            }
            if let Some(e) = &ix.error {
                let (off, msg) = (e.offset, &e.message);
                let c = doc.error_context().unwrap();
                let (l, col) = (c.line, c.col);
                println!(
                    "{}",
                    tr!(
                        "ПОМИЛКА в рядку {l}, позиції {col} (байт {off}): {msg}",
                        "ОШИБКА в строке {l}, позиции {col} (байт {off}): {msg}",
                        "ERROR at line {l}, column {col} (byte {off}): {msg}"
                    )
                );
                print!("{}", c.snippet);
            }
        }
        Some("ls") => {
            let doc = open(&a[2], enc);
            let v = doc.view();
            let mut cur = v.root();
            let mut path = vec![];
            if let Some(p) = a.get(3).filter(|p| !p.is_empty() && *p != "-") {
                for step in p.split('/') {
                    let i: u64 = step.parse().unwrap();
                    let t = Instant::now();
                    let ch = v.children(&cur, i, 1).pop().unwrap_or_else(|| {
                        eprintln!("{}", tr!("немає такого елемента: {i}", "нет такого элемента: {i}", "no such child: {i}"));
                        std::process::exit(1)
                    });
                    if !jview_core::outline::is_container(ch.kind) {
                        let pv = v.preview(&ch, 2000);
                        println!("{}", tr!("значення: {pv}", "значение: {pv}", "value: {pv}"));
                        return;
                    }
                    cur = v.container(ch.value.start);
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    eprintln!("{}", tr!("  крок [{i}] за {ms:.3} мс", "  шаг [{i}] за {ms:.3} мс", "  step [{i}] in {ms:.3} ms"));
                    path.push(ch);
                }
            }
            let (ps, cc) = (v.path_string(&path), cur.child_count);
            println!("{}", tr!("{ps} — дітей: {cc}", "{ps} — детей: {cc}", "{ps} — children: {cc}"));
            let from = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
            let n = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(20);
            let t = Instant::now();
            print_children(&v, &cur, from, n);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!("{}", tr!("  список за {ms:.3} мс", "  список за {ms:.3} мс", "  listed in {ms:.3} ms"));
        }
        Some("replace") if a.len() >= 6 => {
            let doc = open(&a[2], enc);
            let mut o = replace::ReplaceOptions { find: SearchOptions { pattern: a[4].clone(), ..Default::default() }, replacement: a[5].clone() };
            for f in a.iter().skip(6) {
                match f.as_str() {
                    "-c" => o.find.case_sensitive = true,
                    "-r" => o.find.regex = true,
                    "-w" => o.find.whole_word = true,
                    "--keys" => o.find.scope = Scope::Keys,
                    "--values" => o.find.scope = Scope::Values,
                    _ => {}
                }
            }
            if let Err(e) = replace::check(&o) {
                eprintln!("{}", tr!("помилка запиту: {e}", "ошибка запроса: {e}", "query error: {e}"));
                std::process::exit(1);
            }
            let t = Instant::now();
            let mut w = BufWriter::with_capacity(4 << 20, std::fs::File::create(&a[3]).unwrap());
            let n = replace::replace_all(&doc.view(), doc.head(), &o, &mut w, &mut |_, _| true).unwrap().unwrap_or(0);
            w.flush().unwrap();
            let secs = t.elapsed().as_secs_f64();
            println!("{}", tr!("замін: {n} за {secs:.2} с", "замен: {n} за {secs:.2} с", "replacements: {n} in {secs:.2} s"));
        }
        Some("find") => {
            let doc = open(&a[2], enc);
            let v = doc.view();
            let mut o = SearchOptions { pattern: a[3].clone(), ..Default::default() };
            for (i, f) in a.iter().enumerate().skip(4) {
                match f.as_str() {
                    "-i" => o.case_sensitive = false,
                    "-c" => o.case_sensitive = true,
                    "-r" => o.regex = true,
                    "-w" => o.whole_word = true,
                    "--keys" => o.scope = Scope::Keys,
                    "--values" => o.scope = Scope::Values,
                    "--query" | "-q" => o.scope = Scope::Query,
                    "--max" => o.max_results = a[i + 1].parse().unwrap(),
                    _ => {}
                }
            }
            let t = Instant::now();
            let mut hits = vec![];
            let end = search::search(&v, &o, 0, &mut |_, _| true, &mut |h| hits.push(h)).unwrap_or_else(|e| {
                eprintln!("{}", tr!("помилка запиту: {e}", "ошибка запроса: {e}", "query error: {e}"));
                std::process::exit(1)
            });
            let secs = t.elapsed().as_secs_f64();
            let n = hits.len();
            let speed = doc.data().len() as f64 / 1048576.0 / secs.max(1e-9) * if end == SearchEnd::Finished { 1.0 } else { f64::NAN };
            println!("{}", tr!("знайдено {n} за {secs:.2} с ({speed:.0} МБ/с), {end:?}", "найдено {n} за {secs:.2} с ({speed:.0} МБ/с), {end:?}", "found {n} in {secs:.2} s ({speed:.0} MB/s), {end:?}"));
            let t = Instant::now();
            for h in hits.iter().take(10) {
                let loc = h.location.clone().unwrap_or_else(|| v.locate(h.offset));
                let what = match loc.path.last() {
                    Some(ch) => v.preview(ch, 60),
                    None => String::new(),
                };
                println!("  @{} {:?} {} = {}", h.offset, loc.place, v.path_string(&loc.path), what);
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!("{}", tr!("  шляхи для 10 збігів за {ms:.3} мс", "  пути для 10 совпадений за {ms:.3} мс", "  paths for 10 hits in {ms:.3} ms"));
        }
        Some("validate") => {
            let doc = open(&a[2], enc);
            let schema = jview_core::validate::Schema::load(std::path::Path::new(&a[3])).unwrap_or_else(|e| {
                eprintln!("{}", tr!("схема: {e}", "схема: {e}", "schema: {e}"));
                std::process::exit(2)
            });
            let max = a.iter().position(|s| s == "--max").and_then(|i| a.get(i + 1)?.parse().ok()).unwrap_or(1000);
            let t = Instant::now();
            let r = jview_core::validate::validate(&doc.view(), &schema, max, &mut |_, _| true).unwrap();
            for p in &r.problems {
                println!("{}: {}", p.path, p.message);
            }
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{} ({secs:.2} s)", jview_core::validate::summary(&r));
            if !r.problems.is_empty() {
                std::process::exit(1);
            }
        }
        Some("schema") => {
            let doc = open(&a[2], enc);
            let t = Instant::now();
            let name = std::path::Path::new(&a[2]).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let text = jview_core::infer::infer(&doc.view(), &name, &mut |_, _| true).unwrap();
            match a.get(3).filter(|x| !x.starts_with("--")) {
                Some(out) => {
                    std::fs::write(out, &text).unwrap_or_else(|e| {
                        eprintln!("{out}: {e}");
                        std::process::exit(2)
                    });
                    let secs = t.elapsed().as_secs_f64();
                    eprintln!("{out} ({secs:.2} s)");
                }
                None => print!("{text}"),
            }
        }
        Some("diff") => {
            let da = open(&a[2], enc.clone());
            let db = open(&a[3], enc);
            let max = a.iter().position(|s| s == "--max").and_then(|i| a.get(i + 1)?.parse().ok()).unwrap_or(1000);
            let t = Instant::now();
            let r = jview_core::diff::diff(&da.view(), &db.view(), &jview_core::diff::DiffOptions { max }, &mut |_, _| true).unwrap();
            for d in &r.diffs {
                let s = jview_core::diff::sign(d.kind);
                match d.kind {
                    jview_core::diff::DiffKind::Added => println!("{s} {}: {}", d.path, d.right_text),
                    jview_core::diff::DiffKind::Removed => println!("{s} {}: {}", d.path, d.left_text),
                    jview_core::diff::DiffKind::Changed => println!("{s} {}: {} → {}", d.path, d.left_text, d.right_text),
                }
            }
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{} ({secs:.2} s)", jview_core::diff::summary(&r));
            if !r.diffs.is_empty() {
                std::process::exit(1);
            }
        }
        Some(cmd @ ("save" | "convert")) if a.len() >= 4 => {
            // jview-cli save ФАЙЛ ВЫХОД [pretty|min|asis|yaml|xml|json] [ПУТЬ 0/5/2]
            // jview-cli convert ФАЙЛ ВЫХОД.yaml|.xml|.json [ПУТЬ 0/5/2] — формат по расширению
            use jview_core::export::ExportMode;
            use jview_core::transform::Target;
            let doc = open(&a[2], enc);
            let v = doc.view();
            let (mode, path_at) = if cmd == "convert" {
                let t = Target::from_name(&a[3]).unwrap_or_else(|| {
                    eprintln!("{}", tr!("вкажіть вихідний файл .json, .yaml або .xml", "укажите выходной файл .json, .yaml или .xml", "the output file must be .json, .yaml or .xml"));
                    std::process::exit(1)
                });
                // JSON → JSON — просто с отступами
                let same = t == Target::Json && !v.idx.xml;
                (if same { ExportMode::Pretty } else { ExportMode::Convert(t) }, 4)
            } else {
                let m = match a.get(4).map(|s| s.as_str()) {
                    Some("min") => ExportMode::Minify,
                    Some("asis") => ExportMode::AsIs,
                    Some("yaml") => ExportMode::Convert(Target::Yaml),
                    Some("xml") => ExportMode::Convert(Target::Xml),
                    Some("json") => ExportMode::Convert(Target::Json),
                    _ => ExportMode::Pretty,
                };
                (m, 5)
            };
            let mut w = BufWriter::with_capacity(4 << 20, std::fs::File::create(&a[3]).unwrap_or_else(|e| {
                eprintln!("{}", tr!("помилка: {e}", "ошибка: {e}", "error: {e}"));
                std::process::exit(1)
            }));
            let t = Instant::now();
            let r = match a.get(path_at).filter(|p| !p.is_empty() && *p != "-") {
                None => jview_core::export::export_document(&v, mode, &mut w, &mut |_, _| true),
                Some(p) => {
                    let mut list = outline::top_level(&v);
                    let mut node = None;
                    for step in p.split('/') {
                        let i: usize = step.parse().unwrap();
                        let Some(n) = list.get(i).cloned() else {
                            eprintln!("{}", tr!("немає такого елемента: {i}", "нет такого элемента: {i}", "no such child: {i}"));
                            std::process::exit(1)
                        };
                        list = outline::expand(&v, &n);
                        node = Some(n);
                    }
                    jview_core::export::export_node(&v, &node.unwrap(), mode, &mut w, &mut |_, _| true)
                }
            };
            if let Err(e) = r {
                eprintln!("{}", tr!("помилка запису: {e}", "ошибка записи: {e}", "write error: {e}"));
                std::process::exit(1)
            }
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{}", tr!("збережено за {secs:.2} с", "сохранено за {secs:.2} с", "saved in {secs:.2} s"));
        }
        Some("stats") => {
            let doc = open(&a[2], enc);
            let t = Instant::now();
            let st = jview_core::stats::compute(&doc.view(), &mut |_, _| true).unwrap();
            print!("{}", jview_core::stats::report(&st));
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{}", tr!("пораховано за {secs:.2} с", "посчитано за {secs:.2} с", "computed in {secs:.2} s"));
        }
        Some("csv") => {
            // jview-cli csv ФАЙЛ ВЫХОД [ПУТЬ 0/5/2] [--semicolon]
            let doc = open(&a[2], enc);
            let v = doc.view();
            let semi = a.iter().any(|x| x == "--semicolon");
            let path = a.get(4).filter(|p| !p.starts_with("--") && !p.is_empty() && *p != "-");
            let table = match path {
                None => jview_core::table::Table::for_document(&v).or_else(|| {
                    let top = outline::top_level(&v);
                    top.first().and_then(|n| jview_core::table::Table::for_node(&v, n))
                }),
                Some(p) => {
                    let mut list = outline::top_level(&v);
                    let mut node = None;
                    for step in p.split('/') {
                        let i: usize = step.parse().unwrap();
                        let n = list.get(i).cloned().unwrap_or_else(|| {
                            eprintln!("{}", tr!("немає такого елемента: {i}", "нет такого элемента: {i}", "no such child: {i}"));
                            std::process::exit(1)
                        });
                        list = outline::expand(&v, &n);
                        node = Some(n);
                    }
                    jview_core::table::Table::for_node(&v, &node.unwrap())
                }
            };
            let Some(t) = table else {
                eprintln!("{}", tr!("це не схоже на таблицю", "это не похоже на таблицу", "this does not look like a table"));
                std::process::exit(1)
            };
            eprintln!("{}", t.describe());
            let mut f = std::fs::File::create(&a[3]).unwrap();
            let tm = Instant::now();
            t.export_csv(&v, if semi { b';' } else { b',' }, semi, &mut f, &mut |_, _| true).unwrap();
            let secs = tm.elapsed().as_secs_f64();
            eprintln!("{}", tr!("збережено за {secs:.2} с", "сохранено за {secs:.2} с", "saved in {secs:.2} s"));
        }
        Some("gen") => generate(&a[2], a[3].parse().unwrap(), a.get(4).map(|s| s.as_str()).unwrap_or("records")),
        Some("--version") | Some("-V") | Some("version") => println!("jview-cli {}", jview_core::version()),
        _ => {
            let ver = jview_core::version();
            eprintln!(
                "{}",
                tr!(
                    "jview-cli {ver} — консольна утиліта JView\n\n  jview-cli info ФАЙЛ\n  jview-cli ls ФАЙЛ [ШЛЯХ 0/5/2] [З_ЯКОГО] [СКІЛЬКИ]\n  jview-cli gen ФАЙЛ МЕГАБАЙТ [records|tiny|ndjson|xml]\n  jview-cli save ФАЙЛ ВИХІД [pretty|min|asis|yaml|xml|json] [ШЛЯХ 0/5/2]\n  jview-cli convert ФАЙЛ ВИХІД.yaml|.xml|.json [ШЛЯХ 0/5/2]\n  jview-cli stats ФАЙЛ\n  jview-cli find ФАЙЛ ТЕКСТ [-c] [-r] [-w] [--keys|--values|--query] [--max N]\n  jview-cli replace ФАЙЛ ВИХІД ТЕКСТ ЗАМІНА [-c] [-r] [-w] [--keys|--values]\n  jview-cli csv ФАЙЛ ВИХІД [ШЛЯХ 0/5/2] [--semicolon]\n  jview-cli diff ФАЙЛ1 ФАЙЛ2 [--max N]\n  jview-cli validate ФАЙЛ СХЕМА [--max N]\n  jview-cli schema ФАЙЛ [ВИХІД]\n  jview-cli --version\n\n  --enc КОДУВАННЯ — відкрити в заданому кодуванні\n  --entry ІМ'Я — який файл відкрити з ZIP\n  Мова: змінна JVIEW_LANG=uk|ru|en",
                    "jview-cli {ver} — консольная утилита JView\n\n  jview-cli info ФАЙЛ\n  jview-cli ls ФАЙЛ [ПУТЬ 0/5/2] [С_КАКОГО] [СКОЛЬКО]\n  jview-cli gen ФАЙЛ МЕГАБАЙТ [records|tiny|ndjson|xml]\n  jview-cli save ФАЙЛ ВЫХОД [pretty|min|asis|yaml|xml|json] [ПУТЬ 0/5/2]\n  jview-cli convert ФАЙЛ ВЫХОД.yaml|.xml|.json [ПУТЬ 0/5/2]\n  jview-cli stats ФАЙЛ\n  jview-cli find ФАЙЛ ТЕКСТ [-c] [-r] [-w] [--keys|--values|--query] [--max N]\n  jview-cli replace ФАЙЛ ВЫХОД ТЕКСТ ЗАМЕНА [-c] [-r] [-w] [--keys|--values]\n  jview-cli csv ФАЙЛ ВЫХОД [ПУТЬ 0/5/2] [--semicolon]\n  jview-cli diff ФАЙЛ1 ФАЙЛ2 [--max N]\n  jview-cli validate ФАЙЛ СХЕМА [--max N]\n  jview-cli schema ФАЙЛ [ВЫХОД]\n  jview-cli --version\n\n  --enc КОДИРОВКА — открыть в заданной кодировке\n  --entry ИМЯ — какой файл открыть из ZIP\n  Язык: переменная JVIEW_LANG=uk|ru|en",
                    "jview-cli {ver} — JView command-line tool\n\n  jview-cli info FILE\n  jview-cli ls FILE [PATH 0/5/2] [FROM] [COUNT]\n  jview-cli gen FILE MEGABYTES [records|tiny|ndjson|xml]\n  jview-cli save FILE OUT [pretty|min|asis|yaml|xml|json] [PATH 0/5/2]\n  jview-cli convert FILE OUT.yaml|.xml|.json [PATH 0/5/2]\n  jview-cli stats FILE\n  jview-cli find FILE TEXT [-c] [-r] [-w] [--keys|--values|--query] [--max N]\n  jview-cli replace FILE OUT TEXT REPLACEMENT [-c] [-r] [-w] [--keys|--values]\n  jview-cli csv FILE OUT [PATH 0/5/2] [--semicolon]\n  jview-cli diff FILE1 FILE2 [--max N]\n  jview-cli validate FILE SCHEMA [--max N]\n  jview-cli schema FILE [OUT]\n  jview-cli --version\n\n  --enc ENCODING — open with the given encoding\n  --entry NAME — which file to open from a ZIP\n  Language: JVIEW_LANG=uk|ru|en"
                )
            );
        }

    }
}

fn generate(path: &str, mb: u64, kind: &str) {
    let target = mb << 20;
    let mut w = BufWriter::with_capacity(8 << 20, std::fs::File::create(path).unwrap());
    let mut written = 0u64;
    let mut r = 0x2545F4914F6CDD1Du64;
    let mut rnd = move || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r
    };
    let names = ["Олександр", "Марія", "Дмитрий", "Анна", "John", "Øystein", "李雷", "Ґанна", "Ёжик"];
    let cities = ["Київ", "Львів", "Odesa", "Харків", "Berlin", "Дніпро"];
    let esc = |s: &str| s.encode_utf16().map(|u| format!("\\u{:04x}", u)).collect::<String>();
    let mut i = 0u64;
    match kind {
        "xml" => {
            w.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<catalog version=\"3\">\n").unwrap();
            while written < target {
                let name = names[(rnd() % names.len() as u64) as usize];
                let city = cities[(rnd() % cities.len() as u64) as usize];
                let tags: String = (0..rnd() % 4).map(|k| format!("<tag>tag{}</tag>", (k * 7 + i) % 50)).collect();
                let s = format!(
                    "  <user id=\"{i}\" active=\"{}\">\n    <name>{name}</name>\n    <city>{city}</city>\n    <score>{}.{}</score>\n    <tags>{tags}</tags>\n    <address street=\"вул. Хрещатик, {}\" zip=\"0{}\"/>\n    <note><![CDATA[line1\nline2 <b>&</b>]]></note>\n  </user>\n",
                    rnd() % 2 == 0,
                    rnd() % 1000,
                    rnd() % 100,
                    rnd() % 200,
                    rnd() % 10000 + 1000
                );
                w.write_all(s.as_bytes()).unwrap();
                written += s.len() as u64;
                i += 1;
            }
            w.write_all(b"</catalog>\n").unwrap();
        }
        "tiny" => {
            w.write_all(b"[").unwrap();
            while written < target {
                let s = format!("{}[{}],{{\"a\":{}}}", if i > 0 { "," } else { "" }, i, i % 7);
                w.write_all(s.as_bytes()).unwrap();
                written += s.len() as u64;
                i += 1;
            }
            w.write_all(b"]").unwrap();
        }
        _ => {
            let nd = kind == "ndjson";
            if !nd {
                w.write_all(b"{\"meta\": {\"version\": 3, \"source\": \"generator\"},\n \"users\": [\n").unwrap();
            }
            while written < target {
                let name = names[(rnd() % names.len() as u64) as usize];
                let city = cities[(rnd() % cities.len() as u64) as usize];
                let nm = if i % 3 == 0 { esc(name) } else { name.to_string() };
                let tags: Vec<String> = (0..rnd() % 5).map(|k| format!("\"tag{}\"", (k * 7 + i) % 50)).collect();
                let rec = format!(
                    "{{\"id\": {i}, \"name\": \"{nm}\", \"city\": \"{city}\", \"score\": {}.{}, \"active\": {}, \"tags\": [{}], \"address\": {{\"street\": \"вул. Хрещатик, {}\", \"zip\": \"0{}\"}}, \"note\": \"line1\\nline2 \\\"quoted\\\"\"}}",
                    rnd() % 1000,
                    rnd() % 100,
                    rnd() % 2 == 0,
                    tags.join(", "),
                    rnd() % 200,
                    rnd() % 10000 + 1000
                );
                let s = if nd { format!("{rec}\n") } else { format!("{}  {rec}", if i > 0 { ",\n" } else { "" }) };
                w.write_all(s.as_bytes()).unwrap();
                written += s.len() as u64;
                i += 1;
            }
            if !nd {
                w.write_all(b"\n ],\n \"end\": true}\n").unwrap();
            }
        }
    }
    w.flush().unwrap();
    let mb = written as f64 / 1048576.0;
    println!("{}", tr!("записано {i} елементів, {mb:.1} МБ", "записано {i} элементов, {mb:.1} МБ", "wrote {i} items, {mb:.1} MB"));
}
