/// Where the host token is looked for without `CHAPPE_HOST_TOKEN_FILE`, in order:
/// `$XDG_CONFIG_HOME`, `%APPDATA%`, then `~/.config` (`~` is `HOME` or `USERPROFILE`), each
/// followed by `chappe/host-token`. The first file that exists is used. `chappe doctor`
/// keeps the same list (`host_token_candidates` in its module): change both together.
pub fn host_token_candidates(
    xdg: Option<&str>,
    appdata: Option<&str>,
    home: Option<&str>,
) -> Vec<String> {
    [xdg, appdata]
        .into_iter()
        .flatten()
        .map(|d| format!("{d}/chappe/host-token"))
        .chain(home.map(|h| format!("{h}/.config/chappe/host-token")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    /// The same table is pinned in `chappe doctor` (`host_token_candidates` there):
    /// the daemon and the doctor must look in the same places in the same order.
    #[test]
    fn host_token_candidates_are_one_ordered_list() {
        let t = |x, a, h| host_token_candidates(x, a, h);
        assert_eq!(
            t(Some("/x"), Some("/a"), Some("/h")),
            [
                "/x/chappe/host-token",
                "/a/chappe/host-token",
                "/h/.config/chappe/host-token"
            ]
        );
        assert_eq!(
            t(None, Some("/a"), Some("/h")),
            ["/a/chappe/host-token", "/h/.config/chappe/host-token"]
        );
        assert_eq!(t(None, None, Some("/h")), ["/h/.config/chappe/host-token"]);
        assert_eq!(t(Some("/x"), None, None), ["/x/chappe/host-token"]);
        assert!(t(None, None, None).is_empty());
    }

    #[test]
    fn a_host_token_in_a_later_candidate_is_still_found() {
        let dir = std::env::temp_dir().join(format!("host-cand-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("home/.config/chappe")).unwrap();
        std::fs::write(dir.join("home/.config/chappe/host-token"), "tok-in-home\n").unwrap();
        let (home, appdata) = (
            dir.join("home").display().to_string(),
            dir.join("nope").display().to_string(),
        );
        let (home, appdata): (&'static str, &'static str) = (
            Box::leak(home.into_boxed_str()),
            Box::leak(appdata.into_boxed_str()),
        );
        // %APPDATA% is set but holds no token: the one under ~/.config, which worked
        // before through CHAPPE_HOST_TOKEN_FILE, is found without it.
        let c = Config::from_lookup(|k| {
            [
                ("APPDATA", appdata),
                ("USERPROFILE", home),
                ("CHAPPE_URL", "http://bus.invalid"),
            ]
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
        })
        .unwrap();
        assert_eq!(c.token, "tok-in-home");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
