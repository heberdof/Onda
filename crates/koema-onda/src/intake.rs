//! What the person hands over to the window (the answer of the file chooser, files dropped on it)
//! and what Onda does with it. The chooser and the drop only collect `gio::File` values; everything
//! that decides lives here, so that a test can give it any list.

use std::path::PathBuf;

use gio::prelude::*;

use crate::i18n::{fill, gettext, ngettext};

/// The files and folders to open, and the ones that cannot be.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intake {
    /// On this computer, in the order given.
    pub paths: Vec<PathBuf>,
    /// Given by an address that is not a place on this computer (a site, a share not mounted): Onda
    /// plays what is here and makes no network request.
    pub elsewhere: Vec<String>,
}

impl Intake {
    pub fn from_files(files: impl IntoIterator<Item = gio::File>) -> Self {
        let mut intake = Self::default();
        for file in files {
            match file.path() {
                Some(path) => intake.paths.push(path),
                None => intake.elsewhere.push(file.uri().to_string()),
            }
        }
        intake
    }

    /// Nothing was handed over.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.elsewhere.is_empty()
    }

    /// What the person should be told about what cannot be opened (empty when all can).
    pub fn said(&self) -> String {
        if self.elsewhere.is_empty() {
            return String::new();
        }
        fill(
            ngettext(
                "{} item não está neste computador e ficou de fora.",
                "{} itens não estão neste computador e ficaram de fora.",
                self.elsewhere.len() as u32,
            ),
            &[&self.elsewhere.len().to_string()],
        )
    }
}

/// What the file chooser answered: the files, nothing (the person closed it without choosing: nothing
/// to do and nothing to say), or that it could not be shown at all.
pub enum Chosen {
    Files(Intake),
    Nothing,
    Failed,
}

/// Reads the chooser's answer.
pub fn chosen(result: Result<gio::ListModel, glib::Error>) -> Chosen {
    match result {
        Ok(model) => Chosen::Files(Intake::from_files(model.iter::<gio::File>().flatten())),
        Err(error) if is_dismissed(&error) => Chosen::Nothing,
        Err(_) => Chosen::Failed,
    }
}

/// Whether the person closed the chooser without choosing.
pub fn is_dismissed(error: &glib::Error) -> bool {
    error.matches(gtk4::DialogError::Dismissed) || error.matches(gio::IOErrorEnum::Cancelled)
}

/// What Onda says when the chooser could not be shown at all.
pub fn chooser_failed() -> String {
    gettext("A caixa de escolher arquivos não abriu. Arraste os arquivos para a janela.")
}
