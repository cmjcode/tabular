# DBA Process Monitoring, User Management & Enterprise Security

Tabular includes a suite of DBA tools for live server inspection, connection management, privilege configuration, and high-security networking.

---

## 🚦 1. Real-Time Processlist & Deadlock Monitor

Located in `src/dba_monitor.rs` (UI) and `crates/tabular-core/src/dba_queries.rs` (headless queries and parsers, also used by MCP agents), this panel provides live visibility into active database sessions and lock contention.

### Capabilities:
- **Multi-Engine Polling**:
  - **PostgreSQL**: `pg_stat_activity` combined with `pg_locks`.
  - **MySQL**: `information_schema.processlist`.
  - **SQL Server**: `sys.dm_exec_requests` joined with `sys.dm_exec_sessions` (including `blocking_session_id`).
  - **SQLite**: a single placeholder row for the local file (SQLite has no server sessions).
- **Lock Dependency Tree**: Displays visual parent-child hierarchies when a transaction is blocked waiting on another transaction holding an exclusive lock. Built from `pg_locks` on PostgreSQL and from `blocking_session_id` on SQL Server.
- **MySQL blocking**: lock waits come from `sys.innodb_lock_waits` / `performance_schema.data_lock_waits` on MySQL 8 and from `information_schema.innodb_lock_waits` on MySQL 5.7 and MariaDB. When neither is readable (missing privilege), the panel says so and shows the plain processlist.
- **Lock details**: the **Locks** button on a session lists the locks it holds or waits for (`pg_locks`, `performance_schema.data_locks`, `sys.dm_tran_locks`) in a panel above the tree.
- **Own session**: Tabular's own monitoring session is marked and cannot be killed from the panel.
- **1-Click Query Termination**:
  - PostgreSQL: Calls `pg_cancel_backend(pid)` or `pg_terminate_backend(pid)`.
  - MySQL: Calls `KILL <connection_id>` or `KILL QUERY <connection_id>`.
  - SQL Server: Calls `KILL <spid>`.
- **Auto-Refresh Rate**: Configurable interval (1s, 2s, 5s, 10s) with manual pause.

---

## 👥 2. User & Privileges Management GUI

Located in `src/user_manager.rs`, this graphical interface replaces manual `CREATE USER` and `GRANT` scripts.

### Capabilities:
- **User Account Management**:
  - List existing database users and assigned roles.
  - Create new users with strong password hashing (`SCRAM-SHA-256`, `caching_sha2_password`).
  - Alter passwords and lock/unlock accounts.
  - SQL Server: server logins and database users are shown together with their type (SQL login, Windows login, contained user) instead of a host. Create User picks the principal type and the database for the user. Server roles and database roles are listed in separate groups. Every command passes the connection's Safety mode.
- **Granular Privilege Matrix**:
  - Visual checkbox matrix for database-level and table-level permissions:
    - Data Privileges: `SELECT`, `INSERT`, `UPDATE`, `DELETE`
    - Schema Privileges: `CREATE`, `ALTER`, `DROP`, `INDEX`
    - Routine Privileges: `EXECUTE`
  - Automatic generation and preview of the resulting `GRANT` / `REVOKE` DDL statements before execution.

---

## 🛡️ 3. Enterprise Security: mTLS & Multi-Hop SSH Bastion

Located in `crates/tabular-core/src/ssh_tunnel.rs` and `crates/tabular-core/src/connection/pool.rs`:

### mTLS (Mutual TLS):
- Configure custom **CA Certificate** (`ca.pem` / `ca.crt`).
- Configure **Client Certificate** (`client-cert.pem`) and **Private Key** (`client-key.pem`).
- Support for encrypted private keys with interactive passphrase prompts.

### Multi-Hop SSH Bastion Jump:
- Connect to isolated databases residing in private VPCs via intermediate bastion jump hosts (`Local Machine -> Bastion 1 -> Bastion 2 -> Database`).
- Supports SSH key authentication, SSH agent forwarding, and password credentials.
