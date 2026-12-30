//! Ids made from the names people give things.

/// `Børneværelse 2` → `boernevaerelse-2`. The ids name files, so nothing
/// but a-z, 0-9 and - gets in. `fallback` if that leaves nothing.
#[must_use]
pub fn slug(name: &str, fallback: &str) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' => slug.push(c),
            'æ' | 'ä' => slug.push_str("ae"),
            'ø' | 'ö' => slug.push_str("oe"),
            'å' => slug.push_str("aa"),
            'ü' => slug.push('u'),
            'é' | 'è' | 'ê' => slug.push('e'),
            _ if !slug.is_empty() && !slug.ends_with('-') => slug.push('-'),
            _ => {}
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { fallback } else { slug }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn ids_are_safe_file_names() {
        for (name, id) in [
            ("Stue", "stue"),
            ("Børneværelse 2", "boernevaerelse-2"),
            ("Gang (øverst)", "gang-oeverst"),
            ("../../etc", "etc"),
            ("客厅", "room"),
        ] {
            assert_eq!(slug(name, "room"), id);
        }
    }
}
