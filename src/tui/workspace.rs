use super::*;
impl Ui {
    pub(super) fn split_workspace(&self, view: &mut [String], left: usize, w: usize) {
        let mut rows = vec![format!("{BOLD}{CYAN}Workspace{RST}")];
        let mut files = vec![];
        let mut latest = None;
        let mut notices = vec![];
        for it in self.items.iter().rev().take(100) {
            if let Kind::Tool {
                name, input, done, ..
            } = &it.kind
            {
                let Some(path) = input["path"].as_str() else {
                    continue;
                };
                if files.len() < 4 && !files.contains(&path) {
                    files.push(path);
                    rows.push(format!(
                        "{PLUM_MUTED}{}  {}{RST}",
                        sanitize_raw(name),
                        sanitize_raw(path).replace('\n', " ")
                    ))
                }
                if let Some((ok, out)) = done {
                    if !ok && notices.is_empty() {
                        notices.push(sanitize_raw(out.lines().next().unwrap_or("")).into_owned())
                    }
                    if matches!(name.as_str(), "edit" | "write" | "read") && latest.is_none() {
                        latest = Some((name, input, out));
                    }
                    if name == "edit" && notices.is_empty() {
                        notices = render_post_edit_notices(
                            &extract_post_edit_notices(&sanitize_raw(out)).0,
                            w,
                            false,
                        )
                    }
                }
            }
        }
        if !notices.is_empty() {
            rows.push(format!("{CYAN}Diagnostics{RST}"));
            rows.extend(notices.into_iter().take(3))
        }
        let path = self.workspace.as_deref().unwrap_or("");
        if !path.is_empty() {
            rows.push(format!("{CYAN}{}{RST}", sanitize_raw(path)));
            let body = pinned_text(path);
            rows.extend(
                sanitize_raw(&body)
                    .lines()
                    .take(view.len())
                    .map(|l| highlight_code_line(l, lang_from_path(path))),
            );
        } else if let Some((name, input, out)) = latest {
            rows.push(format!(
                "{CYAN}{}{RST}",
                sanitize_raw(input["path"].as_str().unwrap_or(""))
            ));
            if name == "edit" {
                rows.extend(
                    edit_diff_lines(input, out)
                        .iter()
                        .take(view.len())
                        .map(|l| colorize_diff_line(&sanitize_raw(l), w)),
                )
            } else {
                rows.extend(
                    sanitize_raw(input["content"].as_str().unwrap_or(out))
                        .lines()
                        .take(view.len())
                        .map(String::from),
                )
            }
        } else {
            rows.push("Waiting for file activity".into());
            rows.push("/workspace PATH to pin a file".into())
        }
        for (i, l) in view.iter_mut().enumerate() {
            let a = trunc_styled(l, left);
            let b = rows.get(i).map_or(String::new(), |r| {
                trunc_styled(&r.replace(['\n', '\r'], " "), w)
            });
            *l = format!(
                "{a}{RST}{} {PLUM_FAINT}│{RST} {b}{RST}",
                " ".repeat(left.saturating_sub(vis(&a)))
            );
        }
    }
}

/// The pinned file's text. Frames come up to 60 times a second, and opening a
/// file is slow on Windows (antivirus scans each open), so look at the disk
/// at most twice a second and reread only when the file changed.
fn pinned_text(path: &str) -> String {
    use std::cell::RefCell;
    use std::time::{Duration, Instant, SystemTime};
    type Cached = (String, Instant, Option<(SystemTime, u64)>, String);
    thread_local!(static CACHE: RefCell<Option<Cached>> = const { RefCell::new(None) });
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((p, at, _, body)) = c.as_ref() {
            if p == path && at.elapsed() < Duration::from_millis(500) {
                return body.clone();
            }
        }
        let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() < 1_000_000);
        let stamp = meta.as_ref().and_then(|m| Some((m.modified().ok()?, m.len())));
        if let Some((p, at, old, body)) = c.as_mut() {
            if p == path && stamp.is_some() && *old == stamp {
                *at = Instant::now();
                return body.clone();
            }
        }
        let body = meta.and_then(|_| std::fs::read_to_string(path).ok()).unwrap_or_else(|| "Expected text file under 1 MB".into());
        *c = Some((path.to_string(), Instant::now(), stamp, body.clone()));
        body
    })
}
