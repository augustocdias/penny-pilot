//! Hierarchical categories (ADR-0002): a name and an optional parent. Income and expense
//! transactions are classified by categories; a transfer carries none.

use crate::{Error, Result};

/// The seed categories a new database ships with (spec #25). A user may rename, re-parent
/// or soft-delete any of them, so this list is a starting point, not a closed set.
pub const SEED: [&str; 9] = [
    "Food",
    "Transport",
    "Housing",
    "Utilities",
    "Leisure",
    "Health",
    "Shopping",
    "Salary",
    "Interest",
];

/// A live category. Soft-deleted rows are filtered out before they reach the domain.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

impl Category {
    pub fn new(id: i64, name: impl Into<String>, parent_id: Option<i64>) -> Self {
        Self {
            id,
            name: name.into(),
            parent_id,
        }
    }
}

/// The longest name the API accepts, in characters. SQLite stores the column as TEXT and
/// enforces no length, so this rule is the only cap.
pub const MAX_NAME_CHARS: usize = 255;

/// Trims a requested name and refuses a blank or over-long one.
pub fn validated_name(requested: &str) -> Result<String> {
    let name = requested.trim();

    if name.is_empty() {
        return Err(Error::Invalid("A category needs a name.".to_owned()));
    }

    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid(format!(
            "A category name may be at most {MAX_NAME_CHARS} characters."
        )));
    }

    Ok(name.to_owned())
}

/// Whether `parent_id` may be the parent of the category `id` (`None` for a category that
/// does not exist yet). The parent must be a live category, must not be the category itself,
/// and must not sit under it, so the tree stays acyclic.
pub fn validate_parent(
    categories: &[Category],
    id: Option<i64>,
    parent_id: Option<i64>,
) -> Result<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };

    if Some(parent_id) == id {
        return Err(Error::Invalid(
            "A category cannot be its own parent.".to_owned(),
        ));
    }

    // Walk from the requested parent towards the roots. Reaching `id` means the move would
    // close a loop; a parent that is not in the live set is unknown.
    let mut cursor = Some(parent_id);
    let mut visited = Vec::new();
    while let Some(current) = cursor {
        if Some(current) == id {
            return Err(Error::Invalid(
                "A category cannot be moved under its own descendant.".to_owned(),
            ));
        }

        if visited.contains(&current) {
            break;
        }
        visited.push(current);

        let category = categories
            .iter()
            .find(|category| category.id == current)
            .ok_or_else(|| Error::Invalid("The parent category does not exist.".to_owned()))?;

        cursor = category.parent_id;
    }

    Ok(())
}

/// A category with live children cannot be deleted, so no child is left pointing at a
/// soft-deleted parent.
pub fn ensure_no_children(categories: &[Category], id: i64) -> Result<()> {
    if categories
        .iter()
        .any(|category| category.parent_id == Some(id))
    {
        return Err(Error::Invalid(
            "Delete the child categories first.".to_owned(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Vec<Category> {
        vec![
            Category::new(1, "Food", None),
            Category::new(2, "Groceries", Some(1)),
            Category::new(3, "Restaurants", Some(1)),
            Category::new(4, "Salary", None),
        ]
    }

    #[test]
    fn a_name_is_trimmed_and_a_blank_name_is_refused() {
        assert_eq!(validated_name("  Groceries ").expect("a name"), "Groceries");
        assert!(validated_name("   ").is_err());
    }

    #[test]
    fn a_name_is_capped_at_the_255_characters_the_column_holds() {
        // Two-byte characters, so a byte cap would refuse the longest legal name.
        let longest = "é".repeat(MAX_NAME_CHARS);
        assert!(validated_name(&longest).is_ok());
        assert!(validated_name(&format!("{longest}e")).is_err());
    }

    #[test]
    fn a_top_level_category_needs_no_parent() {
        assert!(validate_parent(&tree(), Some(2), None).is_ok());
    }

    #[test]
    fn a_parent_must_be_a_live_category() {
        assert!(validate_parent(&tree(), Some(2), Some(99)).is_err());
    }

    #[test]
    fn a_category_cannot_be_its_own_parent() {
        assert!(validate_parent(&tree(), Some(1), Some(1)).is_err());
    }

    #[test]
    fn a_category_cannot_move_under_its_own_descendant() {
        assert!(validate_parent(&tree(), Some(1), Some(2)).is_err());
        assert!(validate_parent(&tree(), Some(2), Some(1)).is_ok());
    }

    #[test]
    fn a_category_with_children_cannot_be_deleted() {
        assert!(ensure_no_children(&tree(), 1).is_err());
        assert!(ensure_no_children(&tree(), 2).is_ok());
    }

    #[test]
    fn the_seed_is_nine_unique_top_level_categories() {
        let mut names = SEED.to_vec();
        names.sort_unstable();
        names.dedup();

        assert_eq!(names.len(), SEED.len());
        for expected in [
            "Food",
            "Transport",
            "Housing",
            "Utilities",
            "Leisure",
            "Health",
            "Shopping",
            "Salary",
            "Interest",
        ] {
            assert!(SEED.contains(&expected), "the seed ships {expected}");
        }
    }

    #[test]
    fn the_seed_has_no_transfer_or_income_pseudo_categories() {
        // ADR-0002: transfers and income are transaction types, not categories.
        assert!(!SEED.contains(&"Transfers"));
        assert!(!SEED.contains(&"Income"));
    }
}
