//! Язык интерфейса: українська, русский, English.
//!
//! Язык общий для всего процесса. Строки пишутся прямо на месте:
//! `tr!("Українська {x}", "Русский {x}", "English {x}")` → String.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Uk,
    Ru,
    En,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::Uk, Lang::Ru, Lang::En];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Uk => "uk",
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    /// Название языка на нём самом (для меню выбора).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Uk => "Українська",
            Lang::Ru => "Русский",
            Lang::En => "English",
        }
    }

    /// "uk", "uk-UA", "ua", "ru_RU.UTF-8", "en"... → язык; None, если не наш.
    pub fn from_code(code: &str) -> Option<Lang> {
        let c = code.trim().to_ascii_lowercase();
        if c.starts_with("uk") || c.starts_with("ua") {
            Some(Lang::Uk)
        } else if c.starts_with("ru") || c.starts_with("be") {
            Some(Lang::Ru)
        } else if c.starts_with("en") {
            Some(Lang::En)
        } else {
            None
        }
    }

    /// Язык системы → наш язык (незнакомый → английский).
    pub fn from_system(code: &str) -> Lang {
        Lang::from_code(code).unwrap_or(Lang::En)
    }
}

static LANG: AtomicU8 = AtomicU8::new(2);

pub fn set_lang(l: Lang) {
    LANG.store(
        match l {
            Lang::Uk => 0,
            Lang::Ru => 1,
            Lang::En => 2,
        },
        Ordering::Relaxed,
    );
}

thread_local! {
    static THREAD_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// Язык только для текущего потока (для тестов и фоновых задач).
pub fn set_thread_lang(l: Option<Lang>) {
    THREAD_LANG.with(|t| t.set(l));
}

pub fn lang() -> Lang {
    if let Some(l) = THREAD_LANG.with(|t| t.get()) {
        return l;
    }
    match LANG.load(Ordering::Relaxed) {
        0 => Lang::Uk,
        1 => Lang::Ru,
        _ => Lang::En,
    }
}

/// Язык из переменных окружения (JVIEW_LANG, LC_ALL, LC_MESSAGES, LANG).
pub fn detect_from_env() -> Lang {
    for var in ["JVIEW_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            if let Some(l) = Lang::from_code(&v) {
                return l;
            }
        }
    }
    Lang::En
}

/// Строка на текущем языке. Аргументы подставляются как в `format!`.
#[macro_export]
macro_rules! tr {
    ($uk:literal, $ru:literal, $en:literal $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::Uk => format!($uk),
            $crate::i18n::Lang::Ru => format!($ru),
            $crate::i18n::Lang::En => format!($en),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(Lang::from_code("uk-UA"), Some(Lang::Uk));
        assert_eq!(Lang::from_code("ru_RU.UTF-8"), Some(Lang::Ru));
        assert_eq!(Lang::from_code("de"), None);
        assert_eq!(Lang::from_system("de"), Lang::En);
        let n = 5;
        set_thread_lang(Some(Lang::Uk));
        assert_eq!(tr!("{n} елементів", "{n} элементов", "{n} items"), "5 елементів");
        set_thread_lang(Some(Lang::En));
        assert_eq!(tr!("{n} елементів", "{n} элементов", "{n} items"), "5 items");
    }
}
