//! Impor SQL DDL ke `ErModel`: `CREATE TABLE` (kolom, PK, FK inline dan
//! constraint tabel) dan `ALTER TABLE … ADD [CONSTRAINT …] FOREIGN KEY`.
//! DDL hanya di-parse, tidak pernah dijalankan. Statement lain atau yang
//! gagal di-parse menjadi warning, tidak menggagalkan impor. Headless.

use sqlparser::ast::{
    AlterTableOperation, ColumnOption, Expr, ForeignKeyConstraint, Ident, ObjectName,
    ObjectNamePart, Statement, TableConstraint,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;

use crate::diagram_mermaid::{ErColumn, ErEntity, ErModel, ErRelation, ParsedEr};
use crate::models::enums::DatabaseType;

/// Bagian terakhir nama objek tanpa tanda kutip (`public."Users"` → `Users`).
fn last_part(name: &ObjectName) -> String {
    match name.0.last() {
        Some(ObjectNamePart::Identifier(i)) => i.value.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn idents(cols: &[Ident]) -> Vec<String> {
    cols.iter().map(|i| i.value.clone()).collect()
}

/// Nama kolom dari ekspresi index/PK.
fn expr_name(e: &Expr) -> String {
    match e {
        Expr::Identifier(i) => i.value.clone(),
        Expr::CompoundIdentifier(parts) => {
            parts.last().map(|i| i.value.clone()).unwrap_or_default()
        }
        other => other.to_string(),
    }
}

fn dialect_for(db: Option<&DatabaseType>) -> Box<dyn Dialect> {
    match db {
        Some(DatabaseType::MySQL) => Box::new(MySqlDialect {}),
        Some(DatabaseType::PostgreSQL) => Box::new(PostgreSqlDialect {}),
        Some(DatabaseType::SQLite) => Box::new(SQLiteDialect {}),
        Some(DatabaseType::MsSQL) => Box::new(MsSqlDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

/// Potongan pendek statement untuk warning.
fn snippet(sql: &str) -> String {
    let one_line: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s: String = one_line.chars().take(60).collect();
    if one_line.chars().count() > 60 {
        s.push('…');
    }
    s
}

#[derive(Default)]
struct Builder {
    entities: Vec<ErEntity>,
    relations: Vec<ErRelation>,
    warnings: Vec<String>,
}

impl Builder {
    fn fk(&mut self, n: usize, child: &str, fk: &ForeignKeyConstraint, child_cols: &[String]) {
        let parent_cols = idents(&fk.referred_columns);
        if child_cols.len() != 1 || parent_cols.len() > 1 {
            self.warnings.push(format!(
                "Statement {n}: composite foreign key on {child} skipped"
            ));
            return;
        }
        let parent = last_part(&fk.foreign_table);
        // `REFERENCES t` tanpa kolom: asumsikan PK bernama `id`.
        let parent_column = parent_cols
            .into_iter()
            .next()
            .unwrap_or_else(|| "id".into());
        self.relations.push(ErRelation {
            child: child.to_string(),
            child_column: child_cols[0].clone(),
            parent,
            parent_column,
            inferred: false,
        });
    }

    fn statement(&mut self, n: usize, stmt: &Statement, raw: &str) {
        match stmt {
            Statement::CreateTable(ct) => {
                let name = last_part(&ct.name);
                let mut table_pk: Vec<String> = Vec::new();
                for c in &ct.constraints {
                    if let TableConstraint::PrimaryKey(pk) = c {
                        table_pk.extend(pk.columns.iter().map(|ic| expr_name(&ic.column.expr)));
                    }
                }
                let mut columns = Vec::new();
                for col in &ct.columns {
                    let mut is_pk = table_pk.contains(&col.name.value);
                    let mut not_null = false;
                    for opt in &col.options {
                        match &opt.option {
                            ColumnOption::NotNull => not_null = true,
                            ColumnOption::PrimaryKey(_) => is_pk = true,
                            ColumnOption::ForeignKey(fk) => {
                                self.fk(n, &name, fk, std::slice::from_ref(&col.name.value));
                            }
                            _ => {}
                        }
                    }
                    columns.push(ErColumn {
                        name: col.name.value.clone(),
                        type_name: col.data_type.to_string(),
                        is_pk,
                        is_fk: false,
                        nullable: Some(!not_null && !is_pk),
                    });
                }
                for c in &ct.constraints {
                    if let TableConstraint::ForeignKey(fk) = c {
                        self.fk(n, &name, fk, &idents(&fk.columns));
                    }
                }
                if self.entities.iter().any(|e| e.name == name) {
                    self.warnings.push(format!(
                        "Statement {n}: table {name} is defined twice; the second definition is skipped"
                    ));
                    return;
                }
                self.entities.push(ErEntity {
                    name,
                    columns,
                    ..Default::default()
                });
            }
            Statement::AlterTable(at) => {
                let name = last_part(&at.name);
                let mut used = false;
                for op in &at.operations {
                    match op {
                        AlterTableOperation::AddConstraint {
                            constraint: TableConstraint::ForeignKey(fk),
                            ..
                        } => {
                            self.fk(n, &name, fk, &idents(&fk.columns));
                            used = true;
                        }
                        // pg_dump menulis PK sebagai ALTER TABLE ONLY … ADD CONSTRAINT … PRIMARY KEY.
                        AlterTableOperation::AddConstraint {
                            constraint: TableConstraint::PrimaryKey(pk),
                            ..
                        } => {
                            let cols: Vec<String> = pk
                                .columns
                                .iter()
                                .map(|ic| expr_name(&ic.column.expr))
                                .collect();
                            if let Some(e) = self.entities.iter_mut().find(|e| e.name == name) {
                                for c in e.columns.iter_mut().filter(|c| cols.contains(&c.name)) {
                                    c.is_pk = true;
                                    c.nullable = Some(false);
                                }
                                used = true;
                            }
                        }
                        _ => {}
                    }
                }
                if !used {
                    self.warnings
                        .push(format!("Statement {n} skipped: {}", snippet(raw)));
                }
            }
            _ => self
                .warnings
                .push(format!("Statement {n} skipped: {}", snippet(raw))),
        }
    }
}

/// Parse DDL per statement (`connection::sql::split_sql_segments`, `#`-comment hanya untuk MySQL).
/// Statement yang gagal di-parse atau bukan CREATE TABLE / ALTER TABLE ADD FK menjadi warning.
pub fn parse_ddl(sql: &str, db: Option<&DatabaseType>) -> ParsedEr {
    let hash_comments = matches!(db, Some(DatabaseType::MySQL));
    let dialect = dialect_for(db);
    let mut b = Builder::default();
    let mut n = 0;
    // Baris `GO` (T-SQL, SSMS) memisahkan batch; hanya untuk MsSQL atau dialek tak dikenal.
    let batches = match db {
        Some(DatabaseType::MySQL | DatabaseType::PostgreSQL | DatabaseType::SQLite) => None,
        _ => crate::connection::sql::split_mssql_go_batches(sql),
    }
    .unwrap_or_else(|| vec![sql.to_string()]);
    for batch in &batches {
        for seg in crate::connection::sql::split_sql_segments(batch, hash_comments) {
            let Some(raw) = batch.get(seg.raw.start..seg.body_end) else {
                continue;
            };
            if raw.trim().is_empty() || crate::connection::sql::is_comment_only_statement(raw) {
                continue;
            }
            n += 1;
            let parsed = Parser::parse_sql(dialect.as_ref(), raw)
                .or_else(|_| Parser::parse_sql(&GenericDialect {}, raw));
            match parsed {
                Ok(stmts) => {
                    // Kosong = hanya komentar (mis. `#` MySQL): tidak ada yang dilaporkan.
                    for stmt in &stmts {
                        b.statement(n, stmt, raw);
                    }
                }
                _ => b
                    .warnings
                    .push(format!("Statement {n} skipped: {}", snippet(raw))),
            }
        }
    }
    // Tandai kolom FK dan buang relasi ke tabel yang tidak ada di DDL.
    let known: std::collections::HashSet<String> =
        b.entities.iter().map(|e| e.name.clone()).collect();
    let mut relations = Vec::new();
    for r in std::mem::take(&mut b.relations) {
        if !known.contains(&r.child) || !known.contains(&r.parent) {
            b.warnings.push(format!(
                "Foreign key {}.{} -> {}.{} names a table that is not in the file; skipped",
                r.child, r.child_column, r.parent, r.parent_column
            ));
            continue;
        }
        if let Some(col) = b
            .entities
            .iter_mut()
            .find(|e| e.name == r.child)
            .and_then(|e| e.columns.iter_mut().find(|c| c.name == r.child_column))
        {
            col.is_fk = true;
        }
        relations.push(r);
    }
    ParsedEr {
        model: ErModel {
            entities: b.entities,
            relations,
        },
        warnings: b.warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity<'a>(p: &'a ParsedEr, name: &str) -> &'a ErEntity {
        p.model
            .entities
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no {name}: {:?} / {:?}", p.model.entities, p.warnings))
    }

    fn rels(p: &ParsedEr) -> Vec<String> {
        let mut v: Vec<String> = p
            .model
            .relations
            .iter()
            .map(|r| {
                format!(
                    "{}.{}>{}.{}",
                    r.child, r.child_column, r.parent, r.parent_column
                )
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn create_table_with_inline_pk_and_fk() {
        let p = parse_ddl(
            "CREATE TABLE users (id INT PRIMARY KEY, email VARCHAR(255) NOT NULL);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id), note TEXT);",
            None,
        );
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        let users = entity(&p, "users");
        assert!(users.columns[0].is_pk);
        assert_eq!(users.columns[0].nullable, Some(false));
        assert_eq!(users.columns[1].type_name, "VARCHAR(255)");
        assert_eq!(users.columns[1].nullable, Some(false));
        let orders = entity(&p, "orders");
        assert!(orders.columns[1].is_fk);
        assert_eq!(orders.columns[2].nullable, Some(true));
        assert_eq!(rels(&p), ["orders.user_id>users.id"]);
    }

    #[test]
    fn table_level_constraints() {
        let p = parse_ddl(
            "CREATE TABLE a (id INT, k INT, CONSTRAINT a_pk PRIMARY KEY (id));\nCREATE TABLE b (id INT, a_id INT NOT NULL, PRIMARY KEY (id), CONSTRAINT b_a FOREIGN KEY (a_id) REFERENCES a (id));",
            None,
        );
        assert!(entity(&p, "a").columns[0].is_pk);
        assert!(!entity(&p, "a").columns[1].is_pk);
        assert!(entity(&p, "b").columns[0].is_pk);
        assert_eq!(rels(&p), ["b.a_id>a.id"]);
    }

    #[test]
    fn alter_table_add_foreign_key() {
        let p = parse_ddl(
            "CREATE TABLE a (id INT PRIMARY KEY);\nCREATE TABLE b (a_id INT);\nALTER TABLE b ADD CONSTRAINT fk_b_a FOREIGN KEY (a_id) REFERENCES a (id);",
            None,
        );
        assert_eq!(rels(&p), ["b.a_id>a.id"]);
        assert!(entity(&p, "b").columns[0].is_fk);
    }

    #[test]
    fn quoted_identifiers_have_no_quotes() {
        let p = parse_ddl(
            "CREATE TABLE \"public\".\"Users\" (\"Id\" INT PRIMARY KEY);\nCREATE TABLE \"Orders\" (\"UserId\" INT REFERENCES \"Users\"(\"Id\"));",
            Some(&DatabaseType::PostgreSQL),
        );
        let users = entity(&p, "Users");
        assert_eq!(users.columns[0].name, "Id");
        assert_eq!(rels(&p), ["Orders.UserId>Users.Id"]);
    }

    #[test]
    fn bad_statement_is_warning_not_error() {
        let p = parse_ddl(
            "CREATE TABLE ok (id INT);\nTHIS IS NOT SQL AT ALL;\nCREATE TABLE ok2 (id INT);\nINSERT INTO ok VALUES (1);",
            None,
        );
        assert_eq!(p.model.entities.len(), 2);
        assert!(
            p.warnings
                .iter()
                .any(|w| w.starts_with("Statement 2 skipped: THIS IS NOT SQL")),
            "{:?}",
            p.warnings
        );
        assert!(
            p.warnings
                .iter()
                .any(|w| w.starts_with("Statement 4 skipped"))
        );
    }

    #[test]
    fn mysql_hash_comments() {
        let p = parse_ddl(
            "# dump header\nCREATE TABLE `users` (`id` int NOT NULL AUTO_INCREMENT, PRIMARY KEY (`id`)) ENGINE=InnoDB;\n# trailing comment; with a semicolon\nCREATE TABLE `posts` (`id` int, `user_id` int, CONSTRAINT `fk` FOREIGN KEY (`user_id`) REFERENCES `users` (`id`));",
            Some(&DatabaseType::MySQL),
        );
        assert_eq!(p.model.entities.len(), 2, "{:?}", p.warnings);
        assert!(entity(&p, "users").columns[0].is_pk);
        assert_eq!(rels(&p), ["posts.user_id>users.id"]);
    }

    #[test]
    fn pg_dump_style_schema_imports() {
        let sql = r#"--
-- PostgreSQL database dump
--

SET statement_timeout = 0;
SET client_encoding = 'UTF8';
SELECT pg_catalog.set_config('search_path', '', false);

CREATE SEQUENCE public.users_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE public.users (
    id integer NOT NULL,
    "Email" character varying(255) NOT NULL,
    created_at timestamp without time zone DEFAULT now()
);

CREATE TABLE public.orders (
    id bigint NOT NULL,
    user_id integer,
    total numeric(10,2)
);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

CREATE INDEX orders_user_idx ON public.orders USING btree (user_id);

ALTER TABLE ONLY public.orders
    ADD CONSTRAINT orders_user_fk FOREIGN KEY (user_id) REFERENCES public.users(id);
"#;
        let p = parse_ddl(sql, Some(&DatabaseType::PostgreSQL));
        assert_eq!(p.model.entities.len(), 2, "{:?}", p.warnings);
        assert_eq!(entity(&p, "users").columns[1].name, "Email");
        assert!(
            entity(&p, "users").columns[0].is_pk,
            "PK from ALTER TABLE ONLY"
        );
        assert_eq!(rels(&p), ["orders.user_id>users.id"]);
        // SET x2, SELECT, CREATE SEQUENCE, CREATE INDEX.
        assert_eq!(p.warnings.len(), 5, "{:?}", p.warnings);
        assert!(
            p.warnings.iter().all(|w| w.contains("skipped")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn mssql_brackets() {
        let p = parse_ddl(
            "CREATE TABLE [dbo].[Users] ([Id] INT NOT NULL PRIMARY KEY, [Name] NVARCHAR(50));\nGO\nCREATE TABLE [dbo].[Orders] ([Id] INT, [UserId] INT, CONSTRAINT [FK_O_U] FOREIGN KEY ([UserId]) REFERENCES [dbo].[Users] ([Id]));",
            Some(&DatabaseType::MsSQL),
        );
        assert_eq!(entity(&p, "Users").columns[0].name, "Id");
        assert_eq!(rels(&p), ["Orders.UserId>Users.Id"]);
    }

    #[test]
    fn hostile_input_never_panics() {
        for sql in [
            "",
            ";;;;",
            "CREATE TABLE",
            "CREATE TABLE (",
            "ALTER TABLE x ADD",
            "'unterminated",
            "/* open comment",
            "CREATE TABLE t (a INT REFERENCES);",
            "\u{0}\u{feff}CREATE",
        ] {
            let _ = parse_ddl(sql, None);
            let _ = parse_ddl(sql, Some(&DatabaseType::MySQL));
        }
    }
}
