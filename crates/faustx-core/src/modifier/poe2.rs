use super::{
    GameVersion, Locale, ModifierMatcher, ParsedItem, Resolution, StatKind, match_template,
};

// Clipboard descriptions can include rolls where Trade only describes the effect.
// Match full lines, and only use IDs present in this game's loaded dictionary.
const DAGGER_JA: &[(&str, &str)] = &[
    (
        "435806025",
        "この武器による奇襲ヒットはヒット時に\n与えたダメージの#%と同量の穢れた血を付与する",
    ),
    (
        "435806025",
        "この武器による奇襲ヒットはヒット時に与えたダメージの#%と同量の穢れた血を付与する",
    ),
    (
        "2530234429",
        "奇襲ヒットはダメージの#%と同量の穢れた血を付与する",
    ),
];

const DAGGER_EN: &[(&str, &str)] = &[
    (
        "435806025",
        "ambushing hits with this weapon inflict corrupted blood on\nhit equal to #% of damage dealt",
    ),
    (
        "435806025",
        "ambushing hits with this weapon inflict corrupted blood on hit equal to #% of damage dealt",
    ),
    (
        "2530234429",
        "ambushing hits inflict corrupted blood equal to #% of damage",
    ),
];

const TABLET_JA: &[(&str, &str)] = &[
    (
        "120737942",
        "マップのリチュアルの祭壇は恩寵を追加で#回リロールできる",
    ),
    ("1276056105", "マップで見つかるゴールドが#%追加する"),
    (
        "2734787892",
        "マップのブリーチハイヴのハイヴボーン追加で#ウェーブ",
    ),
];

const TABLET_EN: &[(&str, &str)] = &[
    (
        "120737942",
        "ritual altars in map allow rerolling favours # additional times",
    ),
    (
        "2734787892",
        "breach hives in map have # additional waves of hiveborn monsters",
    ),
    (
        "4104094246",
        "unstable breaches in map take # additional seconds to collapse after timer is filled",
    ),
    (
        "3762913035",
        "unstable breaches in map spawn # additional rare monsters when stabilised",
    ),
];

const NEGATIVE_EN: &[(&str, &str)] = &[
    ("2267564181", "require # fewer enemies to be surrounded"),
    ("3695891184", "lose # life per enemy killed"),
];

pub(super) fn resolve_copy<'a>(
    candidates: &[String],
    item: &ParsedItem,
    matcher: &ModifierMatcher<'a>,
    kind: StatKind,
) -> Option<Resolution<'a>> {
    if item.game != GameVersion::Poe2 {
        return None;
    }
    let tablet = matches!(item.item_class.as_str(), "石板" | "Tablet" | "Tablets");
    if tablet && kind == StatKind::Implicit {
        let text = candidates.get(1)?;
        let singular = match item.source_locale {
            Locale::En => format!("{} use remaining", text.strip_suffix(" uses remaining")?),
            Locale::Ja => text.replace("\n残り使用回数 ", "\n残り使用可能回数 "),
        };
        return super::resolve(
            &[vec![], vec![&singular]],
            item,
            matcher,
            kind,
            None,
            super::MatchMode::Direct,
        );
    }
    let dagger = item.category.as_deref() == Some("weapon.dagger");
    let (templates, negated) = match item.source_locale {
        Locale::Ja if dagger => (DAGGER_JA, false),
        Locale::En if dagger && candidates.first()?.starts_with("ambushing hits ") => {
            (DAGGER_EN, false)
        }
        Locale::Ja if tablet => (TABLET_JA, false),
        Locale::En if tablet => (TABLET_EN, false),
        Locale::En => (NEGATIVE_EN, true),
        Locale::Ja => return None,
    };
    for &(hash, template) in templates {
        let lines = template.lines().count();
        let Some(numbers) = candidates
            .get(lines - 1)
            .and_then(|s| match_template(s, template))
        else {
            continue;
        };
        let stat = matcher.stats.iter().find(|stat| {
            stat.entry.kind == kind
                && stat
                    .entry
                    .stat_id
                    .split_once(".stat_")
                    .is_some_and(|(_, id)| id == hash)
        })?;
        return Some(Resolution {
            entry: stat.entry,
            ids: vec![stat.entry.stat_id],
            numbers,
            lines,
            local: false,
            negated,
        });
    }
    None
}
