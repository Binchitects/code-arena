//! `/plan edit` and `/plan reload`: the plan's file (`.code-arena/plans/NAME.md`, see `ca_tools::plan::file`) kept where
//! the person's editor can open it, and read back as their change. The IDE has its own editor: it asks for the path
//! (`plan_open`) and says when it has saved (`plan_reload`).

use ca_tools::plan::PlanBook;

/// The plan's file, written now when it is not there, and its path as the person reads it (the folder's own path).
pub fn path(book: &PlanBook) -> Result<std::path::PathBuf, String> {
    let Some(file) = book.file() else {
        return Err("Plans are not kept as files in this session (plan.file is off).".into());
    };
    file.ensure(book)
}

/// `/plan reload`: what the person changed in the file, applied; a file that cannot be read leaves the plan as it
/// was and says the line.
pub fn reload(book: &PlanBook) -> Result<String, String> {
    let Some(file) = book.file() else {
        return Err("Plans are not kept as files in this session (plan.file is off).".into());
    };
    if book.get().is_empty() {
        return Err("There is no plan.".into());
    }
    file.reload(book)
}

/// `/plan edit`: the plan's file, written now, and where it is. No editor is started from here: the chat holds the
/// terminal (a reader of keys that never ends) and the IDE's driver holds its own stdin and stdout, and an editor
/// started under either would share them. The person opens the file themselves (the IDE asks `plan_open`).
pub fn edit(book: &PlanBook) -> Result<String, String> {
    let path = path(book)?;
    Ok(format!("The plan is in {}: open it in your editor, then say /plan reload.", path.display()))
}

#[cfg(test)]
mod tests;
