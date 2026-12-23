//! The text fields of a message from standard input or a file, so that quoting never eats a
//! message.

use std::io::Read;

use crate::args::Message;

/// `m` with each text field given as `-` read from `stdin` and each `--<field>-file` read.
pub(crate) fn resolve_text(mut m: Message, stdin: &mut dyn Read) -> Result<Message, String> {
    let mut used = false;
    let files = std::mem::take(&mut m.files);
    for (name, field) in [
        ("what", &mut m.what),
        ("why", &mut m.why),
        ("expect", &mut m.expect),
        ("result", &mut m.result),
    ] {
        let file = files.iter().find(|(f, _)| *f == name).map(|(_, p)| p);
        match (field.as_deref(), file) {
            (Some(_), Some(_)) => {
                return Err(format!("--{name} and --{name}-file: give one of them"));
            }
            (Some("-"), None) => {
                if used {
                    return Err("only one field can be read from standard input".into());
                }
                used = true;
                let mut text = String::new();
                stdin
                    .take(1 << 20)
                    .read_to_string(&mut text)
                    .map_err(|e| format!("--{name} -: {e}"))?;
                *field = Some(text);
            }
            (None, Some(path)) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("--{name}-file {path}: {e}"))?;
                *field = Some(text);
            }
            _ => {}
        }
    }
    Ok(m)
}
