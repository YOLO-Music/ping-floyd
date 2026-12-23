//! What settings search looks through: each row says its own name and help as it is built (today's search reads the
//! page), so a new row is found without anyone listing it.
use std::cell::RefCell;

/// A row as built.
#[derive(Debug, Clone)]
pub struct Row {
    /// The row's name.
    pub label: String,
    /// Its line of help and its choices.
    pub help: String,
    /// The name a taken hit lands on (`views::settings::spot`).
    pub spot: Option<&'static str>,
}

thread_local! {
    static ROWS: RefCell<Option<Vec<Row>>> = const { RefCell::new(None) };
}

/// Every row helper calls this; it does nothing outside [`collect`].
pub fn note(label: &str, help: &str) {
    ROWS.with_borrow_mut(|rows| {
        if let Some(rows) = rows {
            rows.push(Row {
                label: label.to_owned(),
                help: help.to_owned(),
                spot: None,
            });
        }
    });
}

/// What a row's choices say, after [`note`]: today's row text has them.
pub fn also(text: impl FnOnce() -> String) {
    ROWS.with_borrow_mut(|rows| {
        if let Some(row) = rows.as_mut().and_then(|r| r.last_mut()) {
            row.help.push(' ');
            row.help.push_str(&text());
        }
    });
}

/// The row just built is the one a search lands on as `control`.
pub fn tag(control: &'static str) {
    ROWS.with_borrow_mut(|rows| {
        if let Some(row) = rows.as_mut().and_then(|r| r.last_mut()) {
            row.spot.get_or_insert(control);
        }
    });
}

/// The rows `build` builds.
pub fn collect(build: impl FnOnce()) -> Vec<Row> {
    ROWS.set(Some(Vec::new()));
    build();
    ROWS.take().unwrap_or_default()
}
