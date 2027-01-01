import { useEffect, useRef } from "react";
import { autocompletion, closeBrackets } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { MariaSQL, MSSQL, MySQL, PostgreSQL, SQLite, sql } from "@codemirror/lang-sql";
import { bracketMatching, defaultHighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { Compartment, EditorState } from "@codemirror/state";
import { oneDark } from "@codemirror/theme-one-dark";
import {
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import type { ThemeMode } from "@/store/workbench";

interface SqlEditorProps {
  value: string;
  onChange: (nextValue: string) => void;
  onRun: (selectedText?: string) => void;
  onRunCurrent?: (cursorOffset: number) => void;
  onCursorChange?: (cursorOffset: number) => void;
  onFormat?: () => void;
  theme: ThemeMode;
  dialect: "mysql" | "mariadb" | "postgres" | "sqlite" | "mssql" | "clickhouse";
  schema?: Record<string, string[]>;
  defaultSchema?: string;
  onSelectionChange?: (selection: string) => void;
}

const baseEditorTheme = EditorView.theme({
  "&": {
    height: "100%",
    fontSize: "13.5px",
    fontFamily:
      '"JetBrains Mono", "Cascadia Code", "Fira Code", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
  },
  ".cm-scroller": {
    overflow: "auto",
    lineHeight: "1.6",
  },
  ".cm-content": {
    padding: "10px 0",
  },
  ".cm-gutters": {
    borderRight: "1px solid var(--border-subtle)",
    backgroundColor: "var(--bg-surface)",
    color: "var(--text-muted)",
  },
  ".cm-focused": {
    outline: "none",
  },
});

const lightEditorTheme = EditorView.theme(
  {
    "&": {
      backgroundColor: "#ffffff",
      color: "#181c26",
    },
    ".cm-activeLine": {
      backgroundColor: "rgba(2, 132, 199, 0.06)",
    },
    ".cm-activeLineGutter": {
      backgroundColor: "rgba(2, 132, 199, 0.08)",
    },
    ".cm-cursor": {
      borderLeftColor: "#0284c7",
    },
  },
  { dark: false },
);

export function SqlEditor({
  value,
  onChange,
  onRun,
  onRunCurrent,
  onCursorChange,
  onFormat,
  theme,
  dialect,
  schema,
  defaultSchema,
  onSelectionChange,
}: SqlEditorProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const viewRef = useRef<EditorView | null>(null);
  const themeCompartmentRef = useRef(new Compartment());
  const sqlCompartmentRef = useRef(new Compartment());

  const onChangeRef = useRef(onChange);
  const onRunRef = useRef(onRun);
  const onRunCurrentRef = useRef(onRunCurrent);
  const onCursorChangeRef = useRef(onCursorChange);
  const onFormatRef = useRef(onFormat);
  const onSelectionRef = useRef(onSelectionChange);
  onChangeRef.current = onChange;
  onRunRef.current = onRun;
  onRunCurrentRef.current = onRunCurrent;
  onCursorChangeRef.current = onCursorChange;
  onFormatRef.current = onFormat;
  onSelectionRef.current = onSelectionChange;

  const buildThemeExtension = (mode: ThemeMode) =>
    mode === "dark"
      ? [oneDark, baseEditorTheme]
      : [syntaxHighlighting(defaultHighlightStyle, { fallback: true }), lightEditorTheme, baseEditorTheme];

  const buildSqlExtension = (
    d: "mysql" | "mariadb" | "postgres" | "sqlite" | "mssql" | "clickhouse",
    s?: Record<string, string[]>,
    def?: string,
  ) =>
    sql({
      dialect:
        d === "mariadb"
          ? MariaSQL
          : d === "postgres"
            ? PostgreSQL
            : d === "sqlite"
              ? SQLite
              : d === "mssql"
                ? MSSQL
                : MySQL,
      schema: s,
      defaultSchema: def,
      upperCaseKeywords: true,
    });

  useEffect(() => {
    if (!containerRef.current) return;

    const runShortcut = keymap.of([
      {
        key: "Mod-Enter",
        run: (view) => {
          const sel = view.state.selection.main;
          const selected = sel.empty ? undefined : view.state.sliceDoc(sel.from, sel.to).trim();
          onRunRef.current(selected || undefined);
          return true;
        },
      },
      {
        key: "Mod-Shift-Enter",
        run: (view) => {
          if (onRunCurrentRef.current) {
            onRunCurrentRef.current(view.state.selection.main.head);
            return true;
          }
          return false;
        },
      },
      {
        key: "Mod-Shift-f",
        run: () => {
          if (onFormatRef.current) {
            onFormatRef.current();
            return true;
          }
          return false;
        },
      },
    ]);

    const state = EditorState.create({
      doc: value,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        history(),
        bracketMatching(),
        closeBrackets(),
        autocompletion(),
        runShortcut,
        keymap.of([...defaultKeymap, ...historyKeymap]),
        themeCompartmentRef.current.of(buildThemeExtension(theme)),
        sqlCompartmentRef.current.of(buildSqlExtension(dialect, schema, defaultSchema)),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            onChangeRef.current(update.state.doc.toString());
          }
          if (update.selectionSet || update.docChanged) {
            onCursorChangeRef.current?.(update.state.selection.main.head);
          }
          if (update.selectionSet && onSelectionRef.current) {
            const sel = update.state.selection.main;
            const text = sel.empty ? "" : update.state.sliceDoc(sel.from, sel.to);
            onSelectionRef.current(text);
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: containerRef.current });
    viewRef.current = view;

    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // Mount once; incremental updates handled via effects below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Sync external document changes (e.g. switching tabs or loading DDL)
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (current !== value) {
      view.dispatch({
        changes: { from: 0, to: current.length, insert: value },
      });
    }
  }, [value]);

  // Reconfigure theme dynamically
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: themeCompartmentRef.current.reconfigure(buildThemeExtension(theme)),
    });
  }, [theme]);

  // Reconfigure SQL dialect & schema completions dynamically
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: sqlCompartmentRef.current.reconfigure(
        buildSqlExtension(dialect, schema, defaultSchema),
      ),
    });
  }, [dialect, schema, defaultSchema]);

  return <div ref={containerRef} className="h-full w-full overflow-hidden select-text" />;
}
