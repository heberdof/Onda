//! The words on the screen: written in Brazilian Portuguese in the code and translated through
//! gettext, with Onda's own domain (`po/en.po` and `po/es.po`).

use std::path::Path;

pub use gettextrs::{gettext, ngettext};

pub const DOMAIN: &str = "koema-onda";

/// Starts the translations: the language is the session's (`LANGUAGE`, `LC_ALL`, `LANG`), the
/// compiled catalogues are under `locale_dir`.
pub fn init(locale_dir: &Path) {
    use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
    // SAFETY: called once at the start, before any thread reads the locale.
    unsafe { setlocale(LocaleCategory::LcAll, "") };
    let _ = bindtextdomain(DOMAIN, locale_dir);
    let _ = bind_textdomain_codeset(DOMAIN, "UTF-8");
    let _ = textdomain(DOMAIN);
}

/// Where the catalogues are: `ONDA_LOCALEDIR`, else the system's.
pub fn locale_dir() -> std::path::PathBuf {
    std::env::var_os("ONDA_LOCALEDIR")
        .map(Into::into)
        .unwrap_or_else(|| "/usr/share/locale".into())
}

/// `m:ss`, or `h:mm:ss` from an hour on, of a time in nanoseconds.
pub fn clock(nanoseconds: u64) -> String {
    let seconds = nanoseconds / 1_000_000_000;
    match seconds >= 3600 {
        true => format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60),
        false => format!("{}:{:02}", seconds / 60, seconds % 60),
    }
}

/// `text` with `{}` replaced by each of `values`, in order (a translation may move them).
pub fn fill(text: String, values: &[&str]) -> String {
    values
        .iter()
        .fold(text, |text, value| text.replacen("{}", value, 1))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_reads_minutes_and_hours() {
        assert_eq!(super::clock(83_000_000_000), "1:23");
        assert_eq!(super::clock(3_725_000_000_000), "1:02:05");
        assert_eq!(super::fill("{} de {}".into(), &["1", "2"]), "1 de 2");
    }
}
