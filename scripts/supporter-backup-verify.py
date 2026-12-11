"""Validate a private D1 SQL export by restoring it into disposable SQLite."""
import json
import pathlib
import re
import sqlite3
import sys

source, migrations, output = map(pathlib.Path, sys.argv[1:])
actual = sqlite3.connect(':memory:')
def authorize(action, first, second, database, trigger):
    if action in (sqlite3.SQLITE_ATTACH, sqlite3.SQLITE_DETACH):
        return sqlite3.SQLITE_DENY
    if action == sqlite3.SQLITE_FUNCTION and (second or '').lower() == 'load_extension':
        return sqlite3.SQLITE_DENY
    if action == sqlite3.SQLITE_PRAGMA and (first or '').lower() in ('writable_schema', 'temp_store_directory', 'data_store_directory'):
        return sqlite3.SQLITE_DENY
    return sqlite3.SQLITE_OK
actual.set_authorizer(authorize)
actual.executescript(source.read_text())
assert actual.execute('PRAGMA integrity_check').fetchall() == [('ok',)]
assert not actual.execute('PRAGMA foreign_key_check').fetchall()
expected = sqlite3.connect(':memory:')
files = sorted(migrations.glob('*.sql'))
for migration in files:
    expected.executescript(migration.read_text())
ledger = [row[0] for row in actual.execute('SELECT name FROM d1_migrations ORDER BY id')]
assert ledger == [file.name for file in files]

def objects(database):
    return database.execute("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT IN ('d1_migrations','_cf_KV') AND tbl_name NOT IN ('d1_migrations','_cf_KV') ORDER BY type,name").fetchall()

def sql_normalize(sql):
    # Preserve string literals exactly while ignoring harmless exported formatting.
    parts = re.split(r"('(?:''|[^'])*')", sql or '')
    return ''.join(part if index % 2 else re.sub(r'[\s`\"\[\]]+', '', part).lower() for index, part in enumerate(parts))

def normalize(rows):
    return [(kind, name, table, sql_normalize(sql)) for kind, name, table, sql in rows]

assert normalize(objects(actual)) == normalize(objects(expected))
counts = {}
for kind, name, _, _ in objects(expected):
    if kind == 'table':
        counts[name] = actual.execute('SELECT COUNT(*) FROM "' + name.replace('"', '""') + '"').fetchone()[0]
assert {'lease_token', 'lease_expires_at'}.issubset({row[1] for row in actual.execute('PRAGMA table_info(webhook_events)')})
output.write_text(json.dumps({'ledger': ledger, 'counts': counts, 'schema': normalize(objects(actual))}, sort_keys=True))
