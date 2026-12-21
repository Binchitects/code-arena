//! `/plan edit` and `/plan reload`: the plan's file (`.code-arena/plans/NAME.md`, see `ca_tools::plan::file`) opened
//! in the person's editor and read back as their change. The IDE has its own editor: it asks for the path
//! (`plan_open`) and says when it has saved (`plan_reload`).

use ca_tools::plan::PlanBook;

/// The program and arguments of the editor from the two variables the person's shell sets (the visual one first):
/// `code --wait` is the program `code` with `--wait`. None when neither says one.
pub fn editor_command(visual: Option<&str>, editor: Option<&str>) -> Option<(String, Vec<String>)> {
    let said = [visual, editor].into_iter().flatten().map(str::trim).find(|s| !s.is_empty())?;
    let mut words = said.split_whitespace().map(str::to_string);
    let program = words.next()?;
    Some((program, words.collect()))
}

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

/// `/plan edit`: opens the file in the editor (`VISUAL`, then `EDITOR`) and waits for it to end; what the person
/// saved is read back as `/plan reload` does. Without an editor the path is said, to open by hand.
pub fn edit(book: &PlanBook) -> Result<String, String> {
    let path = path(book)?;
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    let Some((program, args)) = editor_command(visual.as_deref(), editor.as_deref()) else {
        return Ok(format!(
            "No editor is set (VISUAL or EDITOR). The plan is in {}: edit it, then /plan reload.",
            path.display()
        ));
    };
    let status = std::process::Command::new(&program).args(&args).arg(&path).status().map_err(|e| {
        format!("{program} did not start ({e}). The plan is in {}: edit it, then /plan reload.", path.display())
    })?;
    if !status.success() {
        return Err(format!("{program} ended with {status}: the plan is as it was (/plan reload reads the file)."));
    }
    reload(book)
}

#[cfg(test)]
mod tests;
