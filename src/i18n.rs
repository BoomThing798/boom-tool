use std::sync::atomic::{AtomicBool, Ordering};
static ENGLISH: AtomicBool = AtomicBool::new(false);
pub fn select(language: i32) -> Result<(), String> {
    slint::select_bundled_translation(if language == 1 { "en" } else { "" })
        .map_err(|e| format!("{e:?}"))?;
    ENGLISH.store(language == 1, Ordering::Relaxed);
    Ok(())
}
pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}
pub fn choose<'a>(zh: &'a str, en_text: &'a str) -> &'a str {
    if en() { en_text } else { zh }
}
