//! Notasi relasi diagram: kardinalitas dari metadata kolom dan geometri
//! simbol crow's foot sebagai titik biasa. Kanvas egui dan ekspor SVG
//! menggambar dari geometri yang sama, jadi hasil ekspor sama dengan layar.
//!
//! Modul ini headless (tanpa `egui::Ui`, tanpa `window_egui`); hanya memakai
//! tipe geometri egui.

use crate::models::structs::DiagramNode;
use eframe::egui;
use serde::{Deserialize, Serialize};

/// Kardinalitas satu ujung relasi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    ExactlyOne,
    ZeroOrOne,
    OneOrMany,
    ZeroOrMany,
}

/// Cara menggambar ujung relasi di kanvas dan ekspor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationNotation {
    /// Titik berwarna di kedua ujung (tampilan lama).
    #[default]
    Dots,
    /// Simbol crow's foot (satu / nol-atau-satu / banyak).
    CrowsFoot,
}

/// (ujung child, ujung parent) relasi child.child_col -> parent.parent_col.
pub fn cardinality(
    child: &DiagramNode,
    child_col: &str,
    parent: &DiagramNode,
    parent_col: &str,
) -> (End, End) {
    // Kolom parent tidak menentukan kardinalitas (selalu kunci yang dirujuk).
    let _ = (parent, parent_col);
    let Some(meta) = child.column_info(child_col) else {
        // Tanpa metadata (file diagram lama): anggap banyak ke tepat satu.
        return (End::ZeroOrMany, End::ExactlyOne);
    };
    // Satu-satunya kolom PK child sekaligus FK: tabel perluasan 1:1.
    let pk_count = child.column_meta.iter().filter(|c| c.is_pk).count();
    let child_end = if meta.is_pk && pk_count == 1 {
        End::ZeroOrOne
    } else {
        End::ZeroOrMany
    };
    let parent_end = if meta.nullable == Some(true) {
        End::ZeroOrOne
    } else {
        End::ExactlyOne
    };
    (child_end, parent_end)
}

/// Simbol ujung relasi: kumpulan garis dan lingkaran opsional (pusat, jari-jari).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marker {
    pub lines: Vec<[egui::Pos2; 2]>,
    pub circle: Option<(egui::Pos2, f32)>,
}

/// Simbol ujung di `at`; `outward` = arah keluar dari tabel (-1 kiri, +1 kanan), `size` = panjang simbol (piksel layar).
pub fn marker(at: egui::Pos2, outward: f32, end: End, size: f32) -> Marker {
    let o = outward.signum();
    let o = if o == 0.0 { 1.0 } else { o };
    let half = 0.5 * size;
    // Garis tegak sejauh `k * size` dari tepi tabel.
    let bar = |k: f32| {
        let x = at.x + o * k * size;
        [egui::pos2(x, at.y - half), egui::pos2(x, at.y + half)]
    };
    let circle = Some((egui::pos2(at.x + o * 1.3 * size, at.y), 0.25 * size));
    let apex = egui::pos2(at.x + o * size, at.y);
    let crow = vec![
        [apex, egui::pos2(at.x, at.y - half)],
        [apex, at],
        [apex, egui::pos2(at.x, at.y + half)],
    ];
    match end {
        End::ExactlyOne => Marker {
            lines: vec![bar(0.6), bar(0.9)],
            circle: None,
        },
        End::ZeroOrOne => Marker {
            lines: vec![bar(0.6)],
            circle,
        },
        End::OneOrMany => {
            let mut lines = crow;
            lines.push(bar(1.3));
            Marker {
                lines,
                circle: None,
            }
        }
        End::ZeroOrMany => Marker {
            lines: crow,
            circle,
        },
    }
}

/// Teks tooltip, mis. "many to one (optional)".
pub fn describe(child_end: End, parent_end: End) -> String {
    let word = |e: End| match e {
        End::ExactlyOne | End::ZeroOrOne => "one",
        End::OneOrMany | End::ZeroOrMany => "many",
    };
    let optional = matches!(parent_end, End::ZeroOrOne | End::ZeroOrMany);
    format!(
        "{} to {}{}",
        word(child_end),
        word(parent_end),
        if optional { " (optional)" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{DiagramColumn, ForeignKey};
    use eframe::egui::pos2;

    fn col(name: &str, is_pk: bool, nullable: bool) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            type_name: "int".into(),
            is_pk,
            nullable: Some(nullable),
        }
    }

    fn table(id: &str, cols: Vec<DiagramColumn>) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            columns: cols.iter().map(|c| c.name.clone()).collect(),
            column_meta: cols,
            ..Default::default()
        }
    }

    fn users() -> DiagramNode {
        table(
            "users",
            vec![col("id", true, false), col("name", false, true)],
        )
    }

    fn with_fk(mut n: DiagramNode, column: &str) -> DiagramNode {
        n.foreign_keys.push(ForeignKey {
            constraint_name: "fk".into(),
            table_name: n.id.clone(),
            column_name: column.into(),
            referenced_table_name: "users".into(),
            referenced_column_name: "id".into(),
        });
        n
    }

    #[test]
    fn fk_not_null_is_many_to_exactly_one() {
        let orders = with_fk(
            table(
                "orders",
                vec![col("id", true, false), col("user_id", false, false)],
            ),
            "user_id",
        );
        assert_eq!(
            cardinality(&orders, "user_id", &users(), "id"),
            (End::ZeroOrMany, End::ExactlyOne)
        );
    }

    #[test]
    fn nullable_fk_is_many_to_zero_or_one() {
        let orders = with_fk(
            table(
                "orders",
                vec![col("id", true, false), col("user_id", false, true)],
            ),
            "user_id",
        );
        assert_eq!(
            cardinality(&orders, "user_id", &users(), "id"),
            (End::ZeroOrMany, End::ZeroOrOne)
        );
    }

    #[test]
    fn pk_fk_single_column_is_one_to_one() {
        let profile = with_fk(
            table("profiles", vec![col("user_id", true, false)]),
            "user_id",
        );
        assert_eq!(
            cardinality(&profile, "user_id", &users(), "id"),
            (End::ZeroOrOne, End::ExactlyOne)
        );
        // Bagian dari PK gabungan: tetap "banyak".
        let link = with_fk(
            table(
                "user_roles",
                vec![col("user_id", true, false), col("role_id", true, false)],
            ),
            "user_id",
        );
        assert_eq!(
            cardinality(&link, "user_id", &users(), "id"),
            (End::ZeroOrMany, End::ExactlyOne)
        );
    }

    #[test]
    fn unknown_meta_is_many_to_one() {
        let old = DiagramNode {
            id: "orders".into(),
            columns: vec!["id".into(), "user_id".into()],
            ..Default::default()
        };
        let parent = DiagramNode {
            id: "users".into(),
            columns: vec!["id".into()],
            ..Default::default()
        };
        assert_eq!(
            cardinality(&old, "user_id", &parent, "id"),
            (End::ZeroOrMany, End::ExactlyOne)
        );
    }

    #[test]
    fn crow_marker_has_three_prongs_and_points_outward() {
        let at = pos2(100.0, 50.0);
        let m = marker(at, 1.0, End::ZeroOrMany, 10.0);
        // Tiga cabang bertemu di titik puncak di luar tabel.
        let apex = pos2(110.0, 50.0);
        let prongs: Vec<_> = m.lines.iter().filter(|l| l[0] == apex).collect();
        assert_eq!(prongs.len(), 3);
        let ends: Vec<egui::Pos2> = prongs.iter().map(|l| l[1]).collect();
        assert!(ends.contains(&pos2(100.0, 45.0)));
        assert!(ends.contains(&pos2(100.0, 50.0)));
        assert!(ends.contains(&pos2(100.0, 55.0)));
        let (c, r) = m.circle.expect("zero circle");
        assert_eq!((c, r), (pos2(113.0, 50.0), 2.5));
        // Ke kiri: dicerminkan.
        let left = marker(at, -1.0, End::OneOrMany, 10.0);
        assert!(left.lines.iter().any(|l| l[0] == pos2(90.0, 50.0)));
        assert!(left.circle.is_none());
    }

    #[test]
    fn zero_or_one_marker_has_circle_and_bar() {
        let m = marker(pos2(0.0, 0.0), 1.0, End::ZeroOrOne, 10.0);
        assert_eq!(m.lines, vec![[pos2(6.0, -5.0), pos2(6.0, 5.0)]]);
        assert_eq!(m.circle, Some((pos2(13.0, 0.0), 2.5)));
        let one = marker(pos2(0.0, 0.0), 1.0, End::ExactlyOne, 10.0);
        assert_eq!(
            one.lines,
            vec![
                [pos2(6.0, -5.0), pos2(6.0, 5.0)],
                [pos2(9.0, -5.0), pos2(9.0, 5.0)]
            ]
        );
        assert!(one.circle.is_none());
    }

    #[test]
    fn describe_reads_naturally() {
        assert_eq!(describe(End::ZeroOrMany, End::ExactlyOne), "many to one");
        assert_eq!(
            describe(End::ZeroOrMany, End::ZeroOrOne),
            "many to one (optional)"
        );
        assert_eq!(describe(End::ZeroOrOne, End::ExactlyOne), "one to one");
    }
}
