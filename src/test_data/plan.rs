//! Urutan pengisian tabel. Tabel induk diisi lebih dulu (topological order
//! atas FK di antara tabel target). FK ke diri sendiri dan siklus diputus
//! lewat FK nullable yang diisi pada pass kedua (`UPDATE`); siklus tanpa FK
//! nullable ditolak sebelum apa pun ditulis.

use super::{MAX_ROWS, TableSchema, same_table};

/// Satu tabel dalam rencana.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableStep {
    /// Nama tabel persis seperti di [`TableSchema::name`].
    pub table: String,
    pub rows: usize,
    /// Indeks `TableSchema::fks` yang diisi saat `INSERT`.
    pub insert_fks: Vec<usize>,
    /// Indeks `TableSchema::fks` yang dibiarkan NULL saat `INSERT` lalu diisi
    /// lewat `UPDATE` setelah semua tabel terisi.
    pub deferred_fks: Vec<usize>,
}

/// Rencana lengkap, `steps` sudah dalam urutan insert.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenPlan {
    pub steps: Vec<TableStep>,
}

impl GenPlan {
    pub fn step(&self, table: &str) -> Option<&TableStep> {
        self.steps.iter().find(|s| same_table(&s.table, table))
    }

    pub fn total_rows(&self) -> usize {
        self.steps.iter().map(|s| s.rows).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error("Choose at least one table and a row count above zero")]
    NoRows,
    #[error("Table \"{0}\" was not found")]
    UnknownTable(String),
    #[error("{rows} rows for \"{table}\" is above the limit of {max} rows per table", max = MAX_ROWS)]
    TooManyRows { table: String, rows: usize },
    #[error(
        "These tables reference each other and every foreign key in the loop is NOT NULL, \
         so no row can be inserted first: {}. Make one of these foreign keys nullable or fill the tables by hand",
        tables.join(", ")
    )]
    Cycle { tables: Vec<String> },
}

/// Bangun rencana untuk `targets` (nama tabel, jumlah baris). `tables` berisi
/// skema setiap target (boleh juga tabel induk lain yang tidak diisi).
pub fn build_plan(
    tables: &[TableSchema],
    targets: &[(String, usize)],
) -> Result<GenPlan, PlanError> {
    // Target unik dengan jumlah > 0, urutan pilihan user dipertahankan.
    let mut chosen: Vec<(&TableSchema, usize)> = Vec::new();
    for (name, rows) in targets {
        if *rows == 0 {
            continue;
        }
        if *rows > MAX_ROWS {
            return Err(PlanError::TooManyRows {
                table: name.clone(),
                rows: *rows,
            });
        }
        let schema = tables
            .iter()
            .find(|t| same_table(&t.name, name))
            .ok_or_else(|| PlanError::UnknownTable(name.clone()))?;
        if chosen
            .iter()
            .any(|(t, _)| same_table(&t.name, &schema.name))
        {
            continue;
        }
        chosen.push((schema, *rows));
    }
    if chosen.is_empty() {
        return Err(PlanError::NoRows);
    }

    let target_index = |name: &str| chosen.iter().position(|(t, _)| same_table(&t.name, name));

    // deferred[i] = indeks FK tabel ke-i yang diisi lewat UPDATE.
    let mut deferred: Vec<Vec<usize>> = vec![Vec::new(); chosen.len()];
    // FK ke diri sendiri: nullable → pass kedua; NOT NULL → hanya baris
    // yang sudah ada (diperiksa saat generate).
    for (i, (schema, _)) in chosen.iter().enumerate() {
        for (f, fk) in schema.fks.iter().enumerate() {
            if same_table(&fk.ref_table, &schema.name) && schema.fk_nullable(fk) {
                deferred[i].push(f);
            }
        }
    }

    // Sisi aktif: FK ke target lain yang belum ditunda.
    let parents_of = |i: usize, deferred: &Vec<Vec<usize>>| -> Vec<(usize, usize)> {
        let schema = chosen[i].0;
        schema
            .fks
            .iter()
            .enumerate()
            .filter(|(f, _)| !deferred[i].contains(f))
            .filter_map(|(f, fk)| {
                let p = target_index(&fk.ref_table)?;
                (p != i).then_some((f, p))
            })
            .collect()
    };

    let mut placed: Vec<usize> = Vec::new();
    while placed.len() < chosen.len() {
        let ready = (0..chosen.len()).find(|i| {
            !placed.contains(i)
                && parents_of(*i, &deferred)
                    .iter()
                    .all(|(_, p)| placed.contains(p))
        });
        if let Some(i) = ready {
            placed.push(i);
            continue;
        }
        // Buntu: ada siklus di antara tabel yang tersisa. Tunda FK nullable
        // pertama (urut pilihan user) yang menunjuk tabel tersisa.
        let remaining: Vec<usize> = (0..chosen.len()).filter(|i| !placed.contains(i)).collect();
        let breakable = remaining.iter().find_map(|&i| {
            parents_of(i, &deferred)
                .into_iter()
                .find(|(f, p)| {
                    remaining.contains(p) && chosen[i].0.fk_nullable(&chosen[i].0.fks[*f])
                })
                .map(|(f, _)| (i, f))
        });
        match breakable {
            Some((i, f)) => deferred[i].push(f),
            None => {
                return Err(PlanError::Cycle {
                    tables: remaining
                        .iter()
                        .map(|&i| chosen[i].0.name.clone())
                        .collect(),
                });
            }
        }
    }

    let steps = placed
        .into_iter()
        .map(|i| {
            let (schema, rows) = chosen[i];
            let mut deferred_fks = deferred[i].clone();
            deferred_fks.sort_unstable();
            TableStep {
                table: schema.name.clone(),
                rows,
                insert_fks: (0..schema.fks.len())
                    .filter(|f| !deferred_fks.contains(f))
                    .collect(),
                deferred_fks,
            }
        })
        .collect();
    Ok(GenPlan { steps })
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::*;
    use super::*;

    fn order(plan: &GenPlan) -> Vec<&str> {
        plan.steps.iter().map(|s| s.table.as_str()).collect()
    }

    #[test]
    fn orders_parents_first() {
        let tables = vec![
            table(
                "order_items",
                vec![
                    pk("id"),
                    col("order_id", "integer"),
                    col("product_id", "integer"),
                ],
                vec![
                    fk("order_id", "orders", "id"),
                    fk("product_id", "products", "id"),
                ],
            ),
            table(
                "orders",
                vec![pk("id"), col("customer_id", "integer")],
                vec![fk("customer_id", "customers", "id")],
            ),
            table("customers", vec![pk("id")], vec![]),
            table("products", vec![pk("id")], vec![]),
        ];
        let targets = vec![
            ("order_items".to_string(), 50),
            ("orders".to_string(), 20),
            ("customers".to_string(), 10),
            ("products".to_string(), 5),
        ];
        let plan = build_plan(&tables, &targets).expect("plan");
        let o = order(&plan);
        let pos = |n: &str| o.iter().position(|t| *t == n).expect("present");
        assert!(pos("customers") < pos("orders"));
        assert!(pos("orders") < pos("order_items"));
        assert!(pos("products") < pos("order_items"));
        assert_eq!(plan.total_rows(), 85);
        assert!(plan.steps.iter().all(|s| s.deferred_fks.is_empty()));
    }

    #[test]
    fn parents_outside_the_targets_do_not_block() {
        // `customers` tidak diisi: FK memakai baris yang sudah ada.
        let tables = vec![table(
            "orders",
            vec![pk("id"), col("customer_id", "integer")],
            vec![fk("customer_id", "customers", "id")],
        )];
        let plan = build_plan(&tables, &[("orders".into(), 3)]).expect("plan");
        assert_eq!(plan.steps[0].insert_fks, vec![0]);
    }

    #[test]
    fn self_reference_uses_second_pass() {
        let tables = vec![table(
            "employees",
            vec![pk("id"), nullable(col("manager_id", "integer"))],
            vec![fk("manager_id", "employees", "id")],
        )];
        let plan = build_plan(&tables, &[("employees".into(), 10)]).expect("plan");
        assert_eq!(plan.steps[0].deferred_fks, vec![0]);
        assert!(plan.steps[0].insert_fks.is_empty());
    }

    #[test]
    fn nullable_fk_breaks_a_cycle() {
        let tables = vec![
            table(
                "departments",
                vec![pk("id"), nullable(col("head_id", "integer"))],
                vec![fk("head_id", "people", "id")],
            ),
            table(
                "people",
                vec![pk("id"), col("department_id", "integer")],
                vec![fk("department_id", "departments", "id")],
            ),
        ];
        let plan =
            build_plan(&tables, &[("people".into(), 5), ("departments".into(), 2)]).expect("plan");
        assert_eq!(order(&plan), vec!["departments", "people"]);
        assert_eq!(
            plan.step("departments").expect("step").deferred_fks,
            vec![0]
        );
    }

    #[test]
    fn cycle_without_nullable_fk_is_refused() {
        let tables = vec![
            table(
                "a",
                vec![pk("id"), col("b_id", "integer")],
                vec![fk("b_id", "b", "id")],
            ),
            table(
                "b",
                vec![pk("id"), col("a_id", "integer")],
                vec![fk("a_id", "a", "id")],
            ),
        ];
        let err = build_plan(&tables, &[("a".into(), 1), ("b".into(), 1)]).unwrap_err();
        assert_eq!(
            err,
            PlanError::Cycle {
                tables: vec!["a".into(), "b".into()]
            }
        );
        assert!(err.to_string().contains("NOT NULL"));
    }

    #[test]
    fn limits_and_unknown_tables() {
        let tables = vec![table("t", vec![pk("id")], vec![])];
        assert_eq!(
            build_plan(&tables, &[("t".into(), 0)]),
            Err(PlanError::NoRows)
        );
        assert!(matches!(
            build_plan(&tables, &[("t".into(), MAX_ROWS + 1)]),
            Err(PlanError::TooManyRows { .. })
        ));
        assert_eq!(
            build_plan(&tables, &[("x".into(), 1)]),
            Err(PlanError::UnknownTable("x".into()))
        );
    }
}
