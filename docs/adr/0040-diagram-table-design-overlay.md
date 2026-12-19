# ADR 0040: Table designs as an overlay on the diagram

Status: accepted (Wave 5D)

## Context

The database diagram shows the live schema, which is refreshed from the server
when the diagram opens and on Sync. Users want to sketch new tables and change
existing ones on the canvas and get the DDL for it (forward engineering), like
other modelling tools. Two questions had to be answered: where an unsaved
change lives, and what Tabular does with the generated SQL.

## Decision

- A design is an overlay: `DiagramNode::design: Option<TableDesign>` holds the
  wanted columns and foreign keys. The live `columns`, `column_meta` and
  `foreign_keys` stay as the database reported them, so a schema refresh never
  overwrites a design and a design never pretends to be the database. A new
  table is a detached node whose live fields mirror its design so it draws like
  any other table.
- The overlay is saved with the diagram and synced (it is part of the node in
  the three-way merge), and goes through the canvas undo stack.
- DDL comes from the Schema Compare engine (`schema_compare::script_pair`,
  ADR 0017): the designed tables form the source model, their live definitions
  the target. Only designed tables take part, so nothing else can be dropped.
  Kinds are limited to tables, columns, primary keys and foreign keys, which is
  what the diagram models. The same call gives the rollback script.
- The forward script and the rollback open in two SQL editor tabs on the
  diagram's connection. Tabular never runs them from the diagram; running goes
  through the editor and so through `connection_safety::assess` like any other
  SQL. Dropped columns are listed in the script header.
- After a schema refresh, designs that the database now matches are cleared
  (`diagram_design::reconcile`); partly applied designs stay.
- Tables from linked databases cannot be designed.

## Consequences

- Indexes, checks, views and routines are not designed from the diagram.
- SQLite changes that need a table rebuild appear as `-- manual:` lines, as in
  Schema Compare.
- Type comparisons use the diagram's engine (`DiagramState::engine`); before
  the connection type is known the badge may count a type alias as a change,
  the generated script does not.
