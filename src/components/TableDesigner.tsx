import { useEffect, useState } from "react";
import { CheckCircle2, Loader2, Plus, Save, Trash2 } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type ColumnDesign,
  type ForeignKeyDesign,
  type IndexDesign,
  formatIpcError,
  previewTableDesignDdl,
} from "@/lib/ipc";
import { type DesignerTab, useWorkbenchStore } from "@/store/workbench";

type DesignerSection = "columns" | "indexes" | "foreign_keys" | "sql";

const MYSQL_TYPE_PRESETS = [
  "BIGINT",
  "INT",
  "TINYINT(1)",
  "VARCHAR(255)",
  "TEXT",
  "DECIMAL(10,2)",
  "DOUBLE",
  "DATETIME",
  "TIMESTAMP",
  "DATE",
  "JSON",
  "VARBINARY(255)",
];

const PG_TYPE_PRESETS = [
  "bigint",
  "integer",
  "boolean",
  "text",
  "varchar(255)",
  "numeric(10,2)",
  "double precision",
  "timestamptz",
  "timestamp",
  "date",
  "jsonb",
  "uuid",
  "bytea",
];

const SQLITE_TYPE_PRESETS = ["INTEGER", "TEXT", "REAL", "BLOB", "NUMERIC"];

const MSSQL_TYPE_PRESETS = [
  "INT",
  "BIGINT",
  "BIT",
  "NVARCHAR(255)",
  "NVARCHAR(MAX)",
  "DECIMAL(10,2)",
  "FLOAT",
  "DATETIME2",
  "DATE",
  "UNIQUEIDENTIFIER",
  "VARBINARY(MAX)",
];

const CLICKHOUSE_TYPE_PRESETS = [
  "UInt64",
  "Int64",
  "Int32",
  "String",
  "Float64",
  "Decimal(18,4)",
  "Bool",
  "DateTime64(3)",
  "Date",
  "UUID",
  "LowCardinality(String)",
];

const FK_RULES = ["RESTRICT", "CASCADE", "SET NULL", "NO ACTION"];

export function TableDesigner({ tab }: { tab: DesignerTab }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const updateDraft = useWorkbenchStore((s) => s.updateDesignerDraft);
  const saveDesignerTab = useWorkbenchStore((s) => s.saveDesignerTab);

  const conn = connections.find((c) => c.id === tab.connectionId);
  const dbType = conn?.db_type;
  const isPostgres = dbType === "postgres";
  const isSqlite = dbType === "sqlite";
  const isMssql = dbType === "mssql";
  const isClickhouse = dbType === "clickhouse";
  const typePresets = isPostgres
    ? PG_TYPE_PRESETS
    : isSqlite
      ? SQLITE_TYPE_PRESETS
      : isMssql
        ? MSSQL_TYPE_PRESETS
        : isClickhouse
          ? CLICKHOUSE_TYPE_PRESETS
          : MYSQL_TYPE_PRESETS;

  const [section, setSection] = useState<DesignerSection>("columns");
  const [previewSql, setPreviewSql] = useState<string[]>([]);
  const [previewError, setPreviewError] = useState<string | null>(null);

  useEffect(() => {
    if (section !== "sql") return;
    let active = true;
    setPreviewError(null);
    void previewTableDesignDdl(
      tab.database,
      tab.original,
      tab.draft,
      tab.schema ?? null,
      dbType ?? null,
    )
      .then((stmts) => {
        if (active) setPreviewSql(stmts);
      })
      .catch((err) => {
        if (active) {
          setPreviewSql([]);
          setPreviewError(formatIpcError(err));
        }
      });
    return () => {
      active = false;
    };
  }, [section, tab.database, tab.schema, tab.original, tab.draft, dbType]);

  const draft = tab.draft;

  const patchColumn = (idx: number, patch: Partial<ColumnDesign>) => {
    const next = draft.columns.map((c, i) => (i === idx ? { ...c, ...patch } : c));
    updateDraft(tab.id, { ...draft, columns: next });
  };

  const addColumn = () => {
    updateDraft(tab.id, {
      ...draft,
      columns: [
        ...draft.columns,
        {
          original_name: null,
          name: `col_${draft.columns.length + 1}`,
          column_type: isPostgres
            ? "text"
            : isSqlite
              ? "TEXT"
              : isMssql
                ? "NVARCHAR(255)"
                : isClickhouse
                  ? "String"
                  : "VARCHAR(255)",
          nullable: true,
          primary_key: false,
          auto_increment: false,
          default_value: null,
          comment: "",
        },
      ],
    });
  };

  const removeColumn = (idx: number) => {
    updateDraft(tab.id, {
      ...draft,
      columns: draft.columns.filter((_, i) => i !== idx),
    });
  };

  const patchIndex = (idx: number, patch: Partial<IndexDesign>) => {
    const next = draft.indexes.map((item, i) => (i === idx ? { ...item, ...patch } : item));
    updateDraft(tab.id, { ...draft, indexes: next });
  };

  const addIndex = () => {
    const firstCol = draft.columns[0]?.name ?? "";
    updateDraft(tab.id, {
      ...draft,
      indexes: [
        ...draft.indexes,
        {
          original_name: null,
          name: `idx_${draft.indexes.length + 1}`,
          columns: firstCol ? [firstCol] : [],
          unique: false,
          index_type: "BTREE",
        },
      ],
    });
  };

  const removeIndex = (idx: number) => {
    updateDraft(tab.id, {
      ...draft,
      indexes: draft.indexes.filter((_, i) => i !== idx),
    });
  };

  const patchFk = (idx: number, patch: Partial<ForeignKeyDesign>) => {
    const next = draft.foreign_keys.map((item, i) => (i === idx ? { ...item, ...patch } : item));
    updateDraft(tab.id, { ...draft, foreign_keys: next });
  };

  const addFk = () => {
    updateDraft(tab.id, {
      ...draft,
      foreign_keys: [
        ...draft.foreign_keys,
        {
          original_name: null,
          name: `fk_${draft.name}_${draft.foreign_keys.length + 1}`,
          columns: [],
          ref_table: "",
          ref_columns: ["id"],
          on_delete: "RESTRICT",
          on_update: "RESTRICT",
        },
      ],
    });
  };

  const removeFk = (idx: number) => {
    updateDraft(tab.id, {
      ...draft,
      foreign_keys: draft.foreign_keys.filter((_, i) => i !== idx),
    });
  };

  if (tab.isLoading) {
    return (
      <div
        className="flex h-full items-center justify-center gap-2 text-xs"
        style={{ color: "var(--text-secondary)" }}
      >
        <Loader2 className="h-4 w-4 animate-spin" />
        <span>{t("designer.loading")}</span>
      </div>
    );
  }

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div className="flex h-full min-h-0 flex-col select-text">
      <datalist id="dbcat-type-presets">
        {typePresets.map((preset) => (
          <option key={preset} value={preset} />
        ))}
      </datalist>

      {/* Top meta bar */}
      <div
        className="flex flex-wrap items-end gap-3 border-b px-4 py-3 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <label className="w-48">
          <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
            {t("designer.tableName")}
          </span>
          <input
            type="text"
            value={draft.name}
            onChange={(e) => updateDraft(tab.id, { ...draft, name: e.target.value })}
            className="w-full rounded border px-2.5 py-1 font-mono outline-none focus:border-sky-400"
            style={inputStyle}
          />
        </label>

        {!isPostgres && !isSqlite && !isMssql && (
          <label className="w-36">
            <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
              {t("designer.engine")}
            </span>
            <select
              value={draft.engine}
              onChange={(e) => updateDraft(tab.id, { ...draft, engine: e.target.value })}
              className="w-full rounded border px-2 py-1 font-mono outline-none"
              style={inputStyle}
            >
              {isClickhouse ? (
                <>
                  {!["MergeTree()", "ReplacingMergeTree()", "SummingMergeTree()", "Log", "Memory"].includes(
                    draft.engine,
                  ) &&
                    draft.engine && <option value={draft.engine}>{draft.engine}</option>}
                  <option value="MergeTree()">MergeTree()</option>
                  <option value="ReplacingMergeTree()">ReplacingMergeTree()</option>
                  <option value="SummingMergeTree()">SummingMergeTree()</option>
                  <option value="Log">Log</option>
                  <option value="Memory">Memory</option>
                </>
              ) : (
                <>
                  <option value="InnoDB">InnoDB</option>
                  <option value="MyISAM">MyISAM</option>
                  <option value="MEMORY">MEMORY</option>
                </>
              )}
            </select>
          </label>
        )}

        {!isSqlite && !isMssql && (
          <label className="min-w-48 flex-1">
            <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
              {t("designer.comment")}
            </span>
            <input
              type="text"
              value={draft.comment}
              onChange={(e) => updateDraft(tab.id, { ...draft, comment: e.target.value })}
              className="w-full rounded border px-2.5 py-1 outline-none focus:border-sky-400"
              style={inputStyle}
            />
          </label>
        )}

        <button
          type="button"
          disabled={tab.isSaving}
          onClick={() => {
            void saveDesignerTab(tab.id);
          }}
          className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 text-xs font-medium disabled:opacity-50"
          style={{
            backgroundColor: "var(--accent)",
            color: "var(--accent-fg)",
          }}
        >
          {tab.isSaving ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Save className="h-3.5 w-3.5" />
          )}
          {tab.isSaving ? t("designer.applying") : t("designer.apply")}
        </button>
      </div>

      {/* Status notice */}
      {tab.error && (
        <div
          className="border-b px-4 py-2 font-mono text-xs break-all"
          style={{
            borderColor: "var(--danger)",
            backgroundColor: "rgba(239, 68, 68, 0.1)",
            color: "var(--danger)",
          }}
        >
          {tab.error}
        </div>
      )}
      {tab.savedNotice && (
        <div
          className="flex items-center gap-1.5 border-b px-4 py-2 text-xs"
          style={{
            borderColor: "var(--success)",
            backgroundColor: "rgba(34, 197, 94, 0.1)",
            color: "var(--success)",
          }}
        >
          <CheckCircle2 className="h-3.5 w-3.5" />
          <span>{t("designer.saved")}</span>
        </div>
      )}

      {/* Sub-tabs */}
      <div
        className="flex h-9 shrink-0 items-center gap-1 border-b px-3 text-xs"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {(
          [
            ["columns", `${t("designer.columnsTab")} (${draft.columns.length})`],
            ...(!isClickhouse
              ? ([
                  ["indexes", `${t("designer.indexesTab")} (${draft.indexes.length})`],
                  ["foreign_keys", `${t("designer.foreignKeysTab")} (${draft.foreign_keys.length})`],
                ] as [DesignerSection, string][])
              : []),
            ["sql", t("designer.sqlPreviewTab")],
          ] as [DesignerSection, string][]
        ).map(([key, label]) => (
          <button
            key={key}
            type="button"
            onClick={() => setSection(key)}
            className="cursor-pointer rounded px-2.5 py-1 font-medium"
            style={{
              backgroundColor: section === key ? "var(--bg-canvas)" : "transparent",
              color: section === key ? "var(--text-primary)" : "var(--text-secondary)",
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {/* Section body */}
      <div className="flex-1 overflow-auto p-4 text-xs">
        {section === "columns" && (
          <div className="space-y-3">
            <button
              type="button"
              onClick={addColumn}
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 font-medium"
              style={{
                borderColor: "var(--accent)",
                backgroundColor: "var(--accent-soft)",
                color: "var(--accent)",
              }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("designer.addColumn")}
            </button>

            <div className="overflow-x-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
              <table className="w-full border-collapse text-left font-mono text-xs">
                <thead style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}>
                  <tr>
                    <th className="p-2">{t("designer.colName")}</th>
                    <th className="p-2">{t("designer.colType")}</th>
                    <th className="p-2 text-center">{t("designer.colNullable")}</th>
                    <th className="p-2 text-center">{t("designer.colPk")}</th>
                    <th className="p-2 text-center">{t("designer.colAutoInc")}</th>
                    <th className="p-2">{t("designer.colDefault")}</th>
                    <th className="p-2">{t("designer.colComment")}</th>
                    <th className="w-10 p-2" />
                  </tr>
                </thead>
                <tbody>
                  {draft.columns.map((col, idx) => (
                    <tr
                      key={idx}
                      className="border-t"
                      style={{ borderColor: "var(--border-subtle)" }}
                    >
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={col.name}
                          onChange={(e) => patchColumn(idx, { name: e.target.value })}
                          className="w-36 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          list="dbcat-type-presets"
                          value={col.column_type}
                          onChange={(e) => patchColumn(idx, { column_type: e.target.value })}
                          className="w-36 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5 text-center">
                        <input
                          type="checkbox"
                          checked={col.nullable && !col.primary_key}
                          disabled={col.primary_key}
                          onChange={(e) => patchColumn(idx, { nullable: e.target.checked })}
                        />
                      </td>
                      <td className="p-1.5 text-center">
                        <input
                          type="checkbox"
                          checked={col.primary_key}
                          onChange={(e) =>
                            patchColumn(idx, {
                              primary_key: e.target.checked,
                              nullable: e.target.checked ? false : col.nullable,
                            })
                          }
                        />
                      </td>
                      <td className="p-1.5 text-center">
                        <input
                          type="checkbox"
                          checked={col.auto_increment}
                          onChange={(e) => patchColumn(idx, { auto_increment: e.target.checked })}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={col.default_value ?? ""}
                          onChange={(e) =>
                            patchColumn(idx, {
                              default_value: e.target.value === "" ? null : e.target.value,
                            })
                          }
                          className="w-32 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={col.comment}
                          onChange={(e) => patchColumn(idx, { comment: e.target.value })}
                          className="w-40 rounded border px-2 py-1 font-sans outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5 text-center">
                        <button
                          type="button"
                          onClick={() => removeColumn(idx)}
                          className="cursor-pointer opacity-60 hover:opacity-100"
                          style={{ color: "var(--danger)" }}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}

        {section === "indexes" && (
          <div className="space-y-3">
            <button
              type="button"
              onClick={addIndex}
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 font-medium"
              style={{
                borderColor: "var(--accent)",
                backgroundColor: "var(--accent-soft)",
                color: "var(--accent)",
              }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("designer.addIndex")}
            </button>

            <div className="overflow-x-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
              <table className="w-full border-collapse text-left font-mono text-xs">
                <thead style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}>
                  <tr>
                    <th className="p-2">{t("designer.idxName")}</th>
                    <th className="p-2">{t("designer.idxCols")}</th>
                    <th className="p-2 text-center">{t("designer.idxUnique")}</th>
                    <th className="p-2">{t("designer.idxType")}</th>
                    <th className="w-10 p-2" />
                  </tr>
                </thead>
                <tbody>
                  {draft.indexes.map((idxItem, i) => (
                    <tr key={i} className="border-t" style={{ borderColor: "var(--border-subtle)" }}>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={idxItem.name}
                          onChange={(e) => patchIndex(i, { name: e.target.value })}
                          className="w-44 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={idxItem.columns.join(", ")}
                          onChange={(e) =>
                            patchIndex(i, {
                              columns: e.target.value
                                .split(",")
                                .map((s) => s.trim())
                                .filter(Boolean),
                            })
                          }
                          className="w-60 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5 text-center">
                        <input
                          type="checkbox"
                          checked={idxItem.unique}
                          onChange={(e) => patchIndex(i, { unique: e.target.checked })}
                        />
                      </td>
                      <td className="p-1.5">
                        <select
                          value={idxItem.index_type}
                          onChange={(e) => patchIndex(i, { index_type: e.target.value })}
                          className="rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        >
                          <option value="BTREE">BTREE</option>
                          <option value="FULLTEXT">FULLTEXT</option>
                          <option value="HASH">HASH</option>
                        </select>
                      </td>
                      <td className="p-1.5 text-center">
                        <button
                          type="button"
                          onClick={() => removeIndex(i)}
                          className="cursor-pointer opacity-60 hover:opacity-100"
                          style={{ color: "var(--danger)" }}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}

        {section === "foreign_keys" && (
          <div className="space-y-3">
            <button
              type="button"
              onClick={addFk}
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 font-medium"
              style={{
                borderColor: "var(--accent)",
                backgroundColor: "var(--accent-soft)",
                color: "var(--accent)",
              }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("designer.addFk")}
            </button>

            <div className="overflow-x-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
              <table className="w-full border-collapse text-left font-mono text-xs">
                <thead style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}>
                  <tr>
                    <th className="p-2">{t("designer.fkName")}</th>
                    <th className="p-2">{t("designer.fkCols")}</th>
                    <th className="p-2">{t("designer.fkRefTable")}</th>
                    <th className="p-2">{t("designer.fkRefCols")}</th>
                    <th className="p-2">{t("designer.fkOnDelete")}</th>
                    <th className="p-2">{t("designer.fkOnUpdate")}</th>
                    <th className="w-10 p-2" />
                  </tr>
                </thead>
                <tbody>
                  {draft.foreign_keys.map((fk, i) => (
                    <tr key={i} className="border-t" style={{ borderColor: "var(--border-subtle)" }}>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={fk.name}
                          onChange={(e) => patchFk(i, { name: e.target.value })}
                          className="w-36 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={fk.columns.join(", ")}
                          onChange={(e) =>
                            patchFk(i, {
                              columns: e.target.value
                                .split(",")
                                .map((s) => s.trim())
                                .filter(Boolean),
                            })
                          }
                          className="w-28 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={fk.ref_table}
                          onChange={(e) => patchFk(i, { ref_table: e.target.value })}
                          className="w-32 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <input
                          type="text"
                          value={fk.ref_columns.join(", ")}
                          onChange={(e) =>
                            patchFk(i, {
                              ref_columns: e.target.value
                                .split(",")
                                .map((s) => s.trim())
                                .filter(Boolean),
                            })
                          }
                          className="w-28 rounded border px-2 py-1 outline-none"
                          style={inputStyle}
                        />
                      </td>
                      <td className="p-1.5">
                        <select
                          value={fk.on_delete}
                          onChange={(e) => patchFk(i, { on_delete: e.target.value })}
                          className="rounded border px-1.5 py-1 outline-none"
                          style={inputStyle}
                        >
                          {FK_RULES.map((rule) => (
                            <option key={rule} value={rule}>
                              {rule}
                            </option>
                          ))}
                        </select>
                      </td>
                      <td className="p-1.5">
                        <select
                          value={fk.on_update}
                          onChange={(e) => patchFk(i, { on_update: e.target.value })}
                          className="rounded border px-1.5 py-1 outline-none"
                          style={inputStyle}
                        >
                          {FK_RULES.map((rule) => (
                            <option key={rule} value={rule}>
                              {rule}
                            </option>
                          ))}
                        </select>
                      </td>
                      <td className="p-1.5 text-center">
                        <button
                          type="button"
                          onClick={() => removeFk(i)}
                          className="cursor-pointer opacity-60 hover:opacity-100"
                          style={{ color: "var(--danger)" }}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}

        {section === "sql" && (
          <div>
            {previewError ? (
              <div
                className="rounded border p-3 font-mono text-xs"
                style={{
                  borderColor: "var(--danger)",
                  backgroundColor: "rgba(239, 68, 68, 0.1)",
                  color: "var(--danger)",
                }}
              >
                {previewError}
              </div>
            ) : previewSql.length === 0 ? (
              <div style={{ color: "var(--text-muted)" }}>{t("designer.noChanges")}</div>
            ) : (
              <pre
                className="rounded-lg border p-4 font-mono text-xs leading-6 whitespace-pre-wrap"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                {previewSql.join("\n\n")}
              </pre>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
