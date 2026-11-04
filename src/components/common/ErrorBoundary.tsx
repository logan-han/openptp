import { AlertTriangle, RotateCw } from "lucide-react";
import { Component, type ErrorInfo, type ReactNode } from "react";

import { TechnicalDetails } from "./controls";

interface Props {
  children: ReactNode;
  /** Rendered instead of the children after a crash; defaults to a full-window panel. */
  fallback?: (error: Error) => ReactNode;
  onError?: (error: Error, info: ErrorInfo) => void;
}

interface State {
  error: Error | null;
}

/** Keeps a rendering bug in one part of the window from blanking the whole app. */
export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error("OpenPTP UI error", error, info.componentStack);
    this.props.onError?.(error, info);
  }

  render(): ReactNode {
    const { error } = this.state;
    if (!error) return this.props.children;
    if (this.props.fallback) return this.props.fallback(error);
    return (
      <div className="crash" role="alert">
        <AlertTriangle size={28} aria-hidden />
        <h1>Something went wrong in OpenPTP</h1>
        <p>Reload the window to carry on. The details below help if you report the problem.</p>
        <TechnicalDetails detail={`${error.name}: ${error.message}\n${error.stack ?? ""}`} />
        <button type="button" className="btn btn-primary" onClick={() => window.location.reload()}>
          <RotateCw size={14} aria-hidden />
          Reload
        </button>
      </div>
    );
  }
}
