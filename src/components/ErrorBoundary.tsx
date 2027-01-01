import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, RotateCcw } from "lucide-react";

interface ErrorBoundaryProps {
  children: ReactNode;
  label?: string;
}

interface ErrorBoundaryState {
  error: Error | null;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("[DbCat ErrorBoundary]", error, info.componentStack);
  }

  handleRetry = () => {
    this.setState({ error: null });
  };

  render() {
    if (!this.state.error) {
      return this.props.children;
    }

    return (
      <div
        className="flex h-full min-h-40 w-full items-center justify-center p-6"
        style={{ backgroundColor: "var(--bg-canvas)", color: "var(--text-primary)" }}
      >
        <div
          className="w-full max-w-md space-y-3 rounded-xl border p-5 text-xs"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-strong)",
          }}
        >
          <div className="flex items-center gap-2 font-semibold" style={{ color: "var(--danger)" }}>
            <AlertTriangle className="h-4 w-4 shrink-0" />
            <span>{this.props.label ?? "Unexpected rendering error"}</span>
          </div>
          <pre
            className="max-h-36 overflow-auto rounded border p-2.5 font-mono text-[11px] whitespace-pre-wrap break-words select-text"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-secondary)",
            }}
          >
            {this.state.error.message || String(this.state.error)}
          </pre>
          <div className="flex justify-end">
            <button
              type="button"
              onClick={this.handleRetry}
              className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              <span>Retry</span>
            </button>
          </div>
        </div>
      </div>
    );
  }
}
