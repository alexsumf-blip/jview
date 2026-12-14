//! Консольная утилита для проверки ядра.
//!   jview-cli info FILE
//!   jview-cli ls FILE [ПУТЬ 0/5/2] [С_КАКОГО] [СКОЛЬКО]
//!   jview-cli find FILE ТЕКСТ [-i] [-r] [-w] [--keys|--values] [--max N]
//!   jview-cli gen FILE МЕГАБАЙТ [records|tiny|ndjson]

use jview_core::*;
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
    let t = Instant::now();
    let mut last = Phase::Detecting;
    let doc = Document::open(Path::new(path), &OpenOptions { encoding: enc, temp_dir: None }, &mut |p, d, tot| {
        if p != last {
            eprintln!("  {:?} закончено за {:.2} с", last, t.elapsed().as_secs_f64());
            last = p;
        }
        let _ = (d, tot);
        true
    })
    .unwrap_or_else(|e| {
        eprintln!("ошибка: {e}");
        std::process::exit(1)
    });
    let secs = t.elapsed().as_secs_f64();
    eprintln!(
        "открыт за {:.2} с ({:.0} МБ/с), кодировка {} ({:?}), индекс {:.1} МБ, память процесса {:.1} МБ",
        secs,
        doc.file_size as f64 / 1048576.0 / secs.max(1e-9),
        doc.encoding.encoding.name(),
        doc.encoding.source,
        doc.index.memory_bytes() as f64 / 1048576.0,
        rss_anon_mb()
    );
    doc
}

fn print_children(v: &View, c: &ContainerInfo, from: u64, n: usize) {
    for ch in v.children(c, from, n) {
        let key = v.key_text(&ch).map(|k| format!("{k}: ")).unwrap_or_default();
        println!("  [{}] {}{}", ch.index, key, v.preview(&ch, 80));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let enc = a.iter().position(|s| s == "--enc").map(|i| a[i + 1].clone());
    match a.get(1).map(|s| s.as_str()) {
        Some("info") => {
            let doc = open(&a[2], enc);
            let ix = &doc.index;
            println!("размер: {:.1} МБ", doc.file_size as f64 / 1048576.0);
            println!("значений верхнего уровня: {}", ix.root.child_count);
            println!("больших контейнеров: {}, контрольных точек: {}", ix.containers.len(), ix.checkpoints.len());
            println!("макс. глубина: {}", ix.max_depth);
            if let Some(e) = &ix.error {
                println!("ОШИБКА в позиции {}: {}", e.offset, e.message);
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
                    let ch = v.children(&cur, i, 1).pop().expect("нет такого ребёнка");
                    if !matches!(ch.kind, ValueKind::Object | ValueKind::Array) {
                        println!("значение: {}", v.preview(&ch, 2000));
                        return;
                    }
                    cur = v.container(ch.value.start);
                    eprintln!("  шаг [{i}] за {:.3} мс", t.elapsed().as_secs_f64() * 1000.0);
                    path.push(ch);
                }
            }
            println!("{} — детей: {}", v.path_string(&path), cur.child_count);
            let from = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
            let n = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(20);
            let t = Instant::now();
            print_children(&v, &cur, from, n);
            eprintln!("  список за {:.3} мс", t.elapsed().as_secs_f64() * 1000.0);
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
                    "--max" => o.max_results = a[i + 1].parse().unwrap(),
                    _ => {}
                }
            }
            let t = Instant::now();
            let mut hits = vec![];
            let end = search::search(&v, &o, 0, &mut |_, _| true, &mut |h| hits.push(h)).unwrap_or_else(|e| {
                eprintln!("ошибка запроса: {e}");
                std::process::exit(1)
            });
            let secs = t.elapsed().as_secs_f64();
            println!(
                "найдено {} за {:.2} с ({:.0} МБ/с), {:?}",
                hits.len(),
                secs,
                doc.data().len() as f64 / 1048576.0 / secs.max(1e-9) * if end == SearchEnd::Finished { 1.0 } else { f64::NAN },
                end
            );
            let t = Instant::now();
            for h in hits.iter().take(10) {
                let loc = h.location.clone().unwrap_or_else(|| v.locate(h.offset));
                let what = match loc.path.last() {
                    Some(ch) => v.preview(ch, 60),
                    None => String::new(),
                };
                println!("  @{} {:?} {} = {}", h.offset, loc.place, v.path_string(&loc.path), what);
            }
            eprintln!("  пути для 10 совпадений за {:.3} мс", t.elapsed().as_secs_f64() * 1000.0);
        }
        Some("gen") => generate(&a[2], a[3].parse().unwrap(), a.get(4).map(|s| s.as_str()).unwrap_or("records")),
        Some("--version") | Some("-V") | Some("version") => println!("jview-cli {}", jview_core::version()),
        _ => eprintln!(
            "jview-cli {} — консольная утилита JView\n\n  jview-cli info ФАЙЛ\n  jview-cli ls ФАЙЛ [ПУТЬ 0/5/2] [С_КАКОГО] [СКОЛЬКО]\n  jview-cli find ФАЙЛ ТЕКСТ [-c] [-r] [-w] [--keys|--values] [--max N]\n  jview-cli gen ФАЙЛ МЕГАБАЙТ [records|tiny|ndjson]\n  jview-cli --version\n\n  --enc КОДИРОВКА — открыть в заданной кодировке",
            jview_core::version()
        ),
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
    println!("записано {} элементов, {:.1} МБ", i, written as f64 / 1048576.0);
}
