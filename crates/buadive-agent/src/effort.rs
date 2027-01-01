//! Cheap local classification. No remote prompt and no task history lookup.
use buadive_core::ReasoningEffort::{self, High, Low, Medium};

pub fn choose(goal: &str) -> ReasoningEffort {
    let lower = goal.to_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| !x.is_empty())
        .collect();
    let has = |keys: &[&str]| words.iter().any(|w| keys.contains(w));
    let steps = words
        .iter()
        .filter(|w| matches!(**w, "then" | "and" | "after" | "aur" | "और" | "phir"))
        .count()
        + lower.matches([';', '\n']).count();
    let risk = has(&[
        "delete",
        "erase",
        "overwrite",
        "remove",
        "transfer",
        "payment",
        "purchase",
        "publish",
        "permanently",
        "permissions",
        "migrate",
        "uninstall",
        "hatao",
        "mitao",
    ]);
    let analytical = has(&[
        "debug",
        "diagnose",
        "reconcile",
        "audit",
        "refactor",
        "investigate",
        "architecture",
        "regression",
        "optimise",
        "optimize",
        "implement",
        "benchmark",
        "analyse",
        "analyze",
    ]);
    let compare = has(&[
        "compare",
        "consolidate",
        "merge",
        "verify",
        "validate",
        "review",
        "research",
    ]);
    if risk || analytical || words.len() >= 46 || steps >= 3 || (compare && steps > 0) {
        High
    } else if words.len() <= 12
        && steps == 0
        && !compare
        && (matches!(words.last(), Some(&"kholo" | &"dikhao"))
            || matches!(
                words
                    .iter()
                    .copied()
                    .find(|w| !matches!(*w, "please" | "can" | "you" | "just" | "hey")),
                Some(
                    "open"
                        | "launch"
                        | "start"
                        | "close"
                        | "switch"
                        | "click"
                        | "scroll"
                        | "mute"
                        | "unmute"
                        | "minimise"
                        | "minimize"
                        | "maximise"
                        | "maximize"
                        | "pause"
                        | "play"
                        | "show"
                        | "hide"
                        | "focus"
                        | "zoom"
                        | "kholo"
                        | "खोल"
                )
            ))
        && !has(&[
            "except", "unless", "without", "until", "before", "if", "all", "every", "each",
            "multiple",
        ])
    {
        Low
    } else {
        Medium
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buadive_core::{AppConfig, ProviderKind};
    #[test]
    fn effort_is_local_and_risk_precedes_shortcuts() {
        assert_eq!(choose("Please open Claude."), Low);
        assert_eq!(choose("Chrome mein naya tab kholo"), Low);
        assert_eq!(choose("Open my calendar and summarise tomorrow"), Medium);
        assert_eq!(choose("Open a file without editing it"), Medium);
        assert_eq!(choose("Click delete all"), High);
        assert_eq!(
            choose("Compare both spreadsheets and reconcile the totals"),
            High
        );
        assert_eq!(
            choose("Open a browser and open mail then check it and reply"),
            High
        );
    }
    #[test]
    fn auto_never_changes_the_model_and_preserves_manual_preference() {
        let mut cfg = AppConfig::default();
        cfg.provider = ProviderKind::Claude;
        cfg.model = "claude-sonnet-5-6".into();
        cfg.stuck_escalation_model = "other".into();
        assert!(!cfg.uses_auto_effort());
        cfg.auto_effort = true;
        assert_eq!(cfg.strong_model(), "");
        assert!(cfg.model_effort_label().contains("Auto"));
        cfg.set_ultra_fast_mode(true);
        assert!(!cfg.uses_auto_effort());
    }
}
