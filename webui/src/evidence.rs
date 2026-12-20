//! Evidence labels, the closed L1 status vocabulary, and the glyph shape map.
//!
//! These mappings are the single source for how a status or evidence value is
//! drawn: every status cell, legend and chart caption reads them. A word outside
//! the vocabulary is never translated into a status colour; it becomes 未知 with
//! the foreign value kept beside it.

/// The four evidence levels (docs/ui/data-contract.md). Closed set.
pub const EVIDENCE: [&str; 4] = ["observed", "derived", "inferred", "illustrative"];

pub fn evidence_word(value: &str) -> &'static str {
    match value {
        "observed" => "直接观察",
        "derived" => "确定性推导",
        "inferred" => "推断",
        "illustrative" => "示意（非事实）",
        _ => "尚未核查",
    }
}

/// A glyph shape for an evidence badge. Shape is a second channel beside the
/// word so the four levels are distinguishable without colour.
pub fn evidence_shape(value: &str) -> &'static str {
    match value {
        "observed" => "solid",
        "derived" => "dashed",
        "inferred" => "dotted",
        "illustrative" => "hatched",
        _ => "unknown",
    }
}

/// A short explanation for an evidence badge's title attribute.
pub fn evidence_note(value: &str) -> &'static str {
    match value {
        "observed" => "直接观察：来自网关端点的实测字段",
        "derived" => "确定性推导：由已观察字段按固定规则算出",
        "inferred" => "推断：依据部分证据，可能不完整",
        "illustrative" => "示意（非事实）：设计态占位，不代表运行数据",
        _ => "尚未核查：没有可用证据",
    }
}

/// Normalise a gateway status word into the closed L1 vocabulary.
/// Returns the word to display and whether the gateway sent a foreign value.
pub fn l1(state: &str) -> (&'static str, bool) {
    match crate::models::L1_WORDS.iter().find(|word| **word == state) {
        Some(word) => (word, false),
        None => ("未知", true),
    }
}

/// Whether a status word is a normal (non-attention) state.
pub fn is_normal(state: &str) -> bool {
    matches!(state, "运行中" | "已停用")
}

/// Whether a status word demands attention (drives the strong-mark budget and
/// the overview queue).
pub fn is_attention(state: &str) -> bool {
    matches!(state, "降级" | "需恢复" | "交接中" | "等待批准" | "未知")
}

/// Whether a status word is a declared gap rather than a runtime state.
pub fn is_gap(state: &str) -> bool {
    matches!(
        state,
        "未安装" | "不支持" | "设计未实现" | "尚未核查" | "暂不可用"
    )
}

/// The glyph shape class for a status word.
/// - weak marks (normal states): filled dot for 运行中, hollow ring for 已停用
/// - strong marks (attention): diamond, square, dashed ring, half circle, hollow diamond
/// - gap marks: slash, dashed square, dotted square, ring, broken ring
pub fn shape(state: &str) -> &'static str {
    match state {
        "运行中" => "dot",
        "已停用" => "ring",
        "降级" => "diamond",
        "需恢复" => "square",
        "未知" => "unknown",
        "交接中" => "half",
        "等待批准" => "diamond-open",
        "未安装" => "slash",
        "不支持" => "dashed-square",
        "设计未实现" => "dotted-square",
        "尚未核查" => "ring-open",
        "暂不可用" => "broken-ring",
        _ => "unknown",
    }
}

/// Whether a status word is a strong mark (counts against the per-screen budget).
pub fn is_strong(state: &str) -> bool {
    is_attention(state)
}

/// The tone class for a status word: normal / warn / danger / handoff / info / gap.
pub fn tone(state: &str) -> &'static str {
    match state {
        "运行中" => "success",
        "已停用" => "neutral",
        "降级" => "warn",
        "需恢复" => "danger",
        "交接中" | "等待批准" => "handoff",
        "未知" => "unknown",
        "未安装" | "不支持" | "设计未实现" | "尚未核查" | "暂不可用" => "gap",
        _ => "unknown",
    }
}

/// The evidence level of a chart's data: a series is observed; a derived rate
/// is derived; an illustrative blueprint is illustrative. Never inferred here.
pub fn series_evidence(explicit: Option<&str>, unobserved: bool) -> &'static str {
    if unobserved {
        return "illustrative";
    }
    match explicit {
        Some("observed") => "observed",
        Some("derived") => "derived",
        Some("inferred") => "inferred",
        Some("illustrative") => "illustrative",
        _ => "observed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_l1_vocabulary_has_twelve_words_and_every_one_has_a_shape() {
        assert_eq!(crate::models::L1_WORDS.len(), 12);
        let mut shapes = std::collections::BTreeSet::new();
        for word in crate::models::L1_WORDS {
            let (shown, foreign) = l1(word);
            assert_eq!(shown, word);
            assert!(!foreign);
            assert!(shapes.insert(shape(word)), "shape collision for {word}");
        }
    }

    #[test]
    fn a_foreign_status_word_becomes_unknown_and_is_flagged() {
        assert_eq!(l1("running"), ("未知", true));
        assert_eq!(l1(""), ("未知", true));
        assert_eq!(l1("运行中"), ("运行中", false));
    }

    #[test]
    fn attention_normal_and_gap_classes_are_disjoint() {
        for word in crate::models::L1_WORDS {
            let attention = is_attention(word);
            let gap = is_gap(word);
            assert!(!(attention && gap), "{word}");
            assert_eq!(is_strong(word), attention, "{word}");
        }
        assert!(is_normal("运行中"));
        assert!(is_normal("已停用"));
        assert!(!is_normal("降级"));
    }

    #[test]
    fn evidence_words_are_the_four_closed_labels() {
        assert_eq!(evidence_word("observed"), "直接观察");
        assert_eq!(evidence_word("derived"), "确定性推导");
        assert_eq!(evidence_word("inferred"), "推断");
        assert_eq!(evidence_word("illustrative"), "示意（非事实）");
        assert_eq!(evidence_word("something-else"), "尚未核查");
        assert_eq!(EVIDENCE.len(), 4);
    }

    #[test]
    fn evidence_shapes_are_distinct() {
        let shapes: std::collections::BTreeSet<&str> =
            EVIDENCE.iter().map(|value| evidence_shape(value)).collect();
        assert_eq!(shapes.len(), 4);
        assert_eq!(evidence_shape("unknown"), "unknown");
    }

    #[test]
    fn unobserved_series_are_labelled_illustrative_not_observed() {
        assert_eq!(series_evidence(Some("observed"), true), "illustrative");
        assert_eq!(series_evidence(Some("derived"), false), "derived");
        assert_eq!(series_evidence(None, false), "observed");
    }
}
