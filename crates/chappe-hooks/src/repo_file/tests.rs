use std::path::PathBuf;

use super::*;

/// A directory of this test alone, removed when it ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("chappe-file-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str], cwd: &Dir) -> (i32, String) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let env = Env {
        vars: Default::default(),
        cwd: Some(cwd.0.display().to_string()),
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = dispatch(&args, &env, &mut out, &mut err).unwrap();
    out.extend(err);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn the_working_copy_gives_the_name_of_the_project_and_nothing_else() {
    let dir = Dir::new("project");
    assert_eq!(project_in(&dir.0), None);
    dir.write(
        ".chappe.yaml",
        "project: shop\nlimits: {messages_per_hour: 1}\n",
    );
    assert_eq!(project_in(&dir.0).as_deref(), Some("shop"));
    // A file that is wrong, or both names, names nothing.
    dir.write("chappe.yaml", "project: other\n");
    assert_eq!(project_in(&dir.0), None);
    std::fs::remove_file(dir.0.join(".chappe.yaml")).unwrap();
    assert_eq!(project_in(&dir.0).as_deref(), Some("other"));
    dir.write("chappe.yaml", "colour: red\n");
    assert_eq!(project_in(&dir.0), None);
}

#[test]
fn check_names_file_line_and_reason() {
    let dir = Dir::new("check");
    let (code, out) = run(&["config", "check"], &dir);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("no .chappe.yaml"), "{out}");
    dir.write(".chappe.yaml", "project: shop\nevents: [push]\n");
    let (code, out) = run(&["config", "check"], &dir);
    assert_eq!(code, 1);
    assert!(
        out.contains(".chappe.yaml:2:") && out.contains("push"),
        "{out}"
    );
    dir.write(".chappe.yaml", "");
    assert_eq!(run(&["config", "check"], &dir).0, 0);
    dir.write("other.yaml", "version: 9\n");
    let (code, out) = run(&["config", "check", "other.yaml"], &dir);
    assert!(code == 1 && out.contains("other.yaml:1:"), "{out}");
    assert_eq!(run(&["config", "frob"], &dir).0, 2);
}

#[test]
fn the_view_of_the_service_is_printed_with_the_sources() {
    let body = r#"{"repo":"acme/web","joined":true,"project":"shop","rows":[
        {"name":"project","value":"shop","source":".chappe.yaml"},
        {"name":"limits.messages_per_hour","value":"60","source":"default"}],
        "errors":[{"forge":"github","repo":"acme/web","file":".chappe.yaml","error":"line 2: no"}]}"#;
    let out = show(&serde_json::from_str(body).unwrap());
    assert!(out.contains("acme/web"), "{out}");
    assert!(out.contains("project") && out.contains("shop") && out.contains("(.chappe.yaml)"));
    assert!(out.contains("limits.messages_per_hour") && out.contains("(default)"));
    assert!(out.contains(".chappe.yaml:2: no"), "{out}");
}
