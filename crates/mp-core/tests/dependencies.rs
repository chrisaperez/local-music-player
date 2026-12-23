//! Proves the crates chosen for mp-core build and behave as the port expects.

use icu_collator::Collator;
use icu_collator::options::CollatorOptions;
use unicode_normalization::UnicodeNormalization;

#[test]
fn nfd_and_diacritic_class() {
    let re = regex::Regex::new(r"\p{Diacritic}").expect("Diacritic is supported");
    let decomposed: String = "Beyoncé コーヒー".nfd().collect();
    assert_eq!(re.replace_all(&decomposed, ""), "Beyonce コヒ");
}

#[test]
fn collator_orders_like_locale_compare() {
    let collator =
        Collator::try_new(Default::default(), CollatorOptions::default()).expect("compiled data");
    let mut names = ["b", "Á", "a"];
    names.sort_by(|a, b| collator.compare(a, b));
    assert_eq!(names, ["a", "Á", "b"]);
}

#[test]
fn chrono_gives_a_local_time() {
    let now = chrono::Local::now();
    assert!(chrono::Datelike::year(&now) >= 2026);
}
