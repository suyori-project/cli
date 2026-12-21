use super::*;

#[test]
fn rejects_unknown_or_missing_kind_in_auto_mode() {
    let missing = "apiVersion: suyori.io/v1\n";
    assert!(matches!(
        validate_str(missing, ValidateKind::Auto),
        Err(CliError::UnknownDocumentKind(_))
    ));

    let unknown = "apiVersion: suyori.io/v1\nkind: MysteryKind\n";
    assert!(matches!(
        validate_str(unknown, ValidateKind::Auto),
        Err(CliError::UnknownDocumentKind(_))
    ));
}

#[test]
fn rejects_duplicate_smart_view_and_shelf_ids() {
    let dup_views = r#"
apiVersion: suyori.io/v1
kind: SmartViewBundle
views:
  - id: dup_view
    title: "First"
    domain: anime
    uses: [home]
  - id: dup_view
    title: "Second"
    domain: anime
    uses: [discovery]
"#;
    let err = validate_str(dup_views, ValidateKind::SmartView)
        .expect_err("duplicate smart view id rejected");
    assert!(
        err.to_string()
            .contains("views[1].id has a duplicate smart view id")
    );

    let dup_shelves = r#"
apiVersion: suyori.io/v1
kind: ShelfBundle
policy:
  allow_profile_overrides: false
layouts:
  - placement: home
    shelves:
      - id: same_shelf
        title: "One"
        source:
          smart_view_ref: view_a
      - id: same_shelf
        title: "Two"
        source:
          catalog_ref: cat_a
"#;
    let err =
        validate_str(dup_shelves, ValidateKind::Shelf).expect_err("duplicate shelf id rejected");
    assert!(
        err.to_string()
            .contains("layouts[0].shelves[1].id has a duplicate shelf id")
    );
}
