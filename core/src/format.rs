//! Переформатирование JSON «на лету» по сырым байтам (без разбора в дерево).

use memchr::memchr2;

/// Красивая печать `src` с отступом `indent`. Останавливается, когда вывод
/// достиг `max` байт; возвращает true, если результат обрезан.
pub fn pretty(src: &[u8], indent: &str, max: usize, out: &mut Vec<u8>) -> bool {
    let mut depth = 0usize;
    let mut i = 0usize;
    let n = src.len();
    let nl = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        for _ in 0..depth {
            out.extend_from_slice(indent.as_bytes());
        }
    };
    while i < n {
        if out.len() >= max {
            return true;
        }
        let c = src[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'"' => {
                let s = i;
                i += 1;
                loop {
                    match memchr2(b'"', b'\\', &src[i.min(n)..]) {
                        None => {
                            i = n;
                            break;
                        }
                        Some(k) => {
                            i += k;
                            if src[i] == b'"' {
                                i += 1;
                                break;
                            }
                            i += 2;
                        }
                    }
                }
                let e = i.min(n);
                out.extend_from_slice(&src[s..e]);
            }
            b'{' | b'[' => {
                out.push(c);
                i += 1;
                let mut j = i;
                while j < n && matches!(src[j], b' ' | b'\t' | b'\r' | b'\n') {
                    j += 1;
                }
                if j < n && matches!(src[j], b'}' | b']') {
                    out.push(src[j]);
                    i = j + 1;
                } else {
                    depth += 1;
                    nl(out, depth);
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                nl(out, depth);
                out.push(c);
                i += 1;
            }
            b',' => {
                out.push(b',');
                nl(out, depth);
                i += 1;
            }
            b':' => {
                out.extend_from_slice(b": ");
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    false
}

/// Минификация: убирает все пробелы вне строк.
pub fn minify(src: &[u8], out: &mut Vec<u8>) {
    let mut i = 0usize;
    let n = src.len();
    while i < n {
        let c = src[i];
        if c == b'"' {
            let s = i;
            i += 1;
            loop {
                match memchr2(b'"', b'\\', &src[i.min(n)..]) {
                    None => {
                        i = n;
                        break;
                    }
                    Some(k) => {
                        i += k;
                        if src[i] == b'"' {
                            i += 1;
                            break;
                        }
                        i += 2;
                    }
                }
            }
            out.extend_from_slice(&src[s..i.min(n)]);
        } else {
            if !matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
                out.push(c);
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_and_minify() {
        let src = br#"{"a":[1,2,{}],"b":{"c":"x, y: [z]"},"d":[ ]}"#;
        let mut out = vec![];
        assert!(!pretty(src, "  ", usize::MAX, &mut out));
        let s = String::from_utf8(out).unwrap();
        assert_eq!(s, "{\n  \"a\": [\n    1,\n    2,\n    {}\n  ],\n  \"b\": {\n    \"c\": \"x, y: [z]\"\n  },\n  \"d\": []\n}");
        let mut m = vec![];
        minify(s.as_bytes(), &mut m);
        assert_eq!(m, br#"{"a":[1,2,{}],"b":{"c":"x, y: [z]"},"d":[]}"#);
    }
}
