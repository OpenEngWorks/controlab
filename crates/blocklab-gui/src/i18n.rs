//! UI labels shared by the native shell and its diagram viewport.
//! The language belongs to the egui context, never to a process-global setting.
use eframe::egui;
use std::{collections::HashMap, sync::OnceLock};

pub fn set_english(ctx: &egui::Context, english: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("controlab-english"), english));
    ctx.request_repaint();
}

pub fn english(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new("controlab-english")))
        .unwrap_or(false)
}

struct Catalog {
    labels: HashMap<String, String>,
    templates: Vec<(String, String, String)>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut labels: HashMap<String, String> =
            serde_json::from_str(include_str!("../../../assets/locales/en.json"))
                .expect("English catalog");
        let extra: HashMap<String, String> =
            serde_json::from_str(include_str!("../../../assets/locales/ui-en.json"))
                .expect("English UI catalog");
        let mut templates = vec![];
        for (key, value) in extra {
            if let Some((before, after)) = key.split_once("{}") {
                templates.push((before.to_owned(), after.to_owned(), value));
            } else {
                labels.insert(key, value);
            }
        }
        // Prefer the most specific match. Only the surrounding label is translated,
        // never a filename, formula or other content interpolated into it.
        templates.sort_by_key(|(a, b, _)| std::cmp::Reverse(a.len() + b.len()));
        for (key, value) in labels.clone() {
            labels
                .entry(key.to_uppercase())
                .or_insert_with(|| value.to_uppercase());
        }
        Catalog { labels, templates }
    })
}

pub fn tr(ctx: &egui::Context, text: &str) -> String {
    if !english(ctx) {
        return text.to_owned();
    }
    let c = catalog();
    if let Some(translated) = c.labels.get(text) {
        return translated.clone();
    }
    for (before, after, template) in &c.templates {
        if let Some(value) = text
            .strip_prefix(before)
            .and_then(|t| t.strip_suffix(after))
        {
            return template.replacen("{}", value, 1);
        }
    }
    text.to_owned()
}
