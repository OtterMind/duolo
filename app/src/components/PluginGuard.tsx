import type { ComponentType } from "react";
import { api } from "../lib/api";
import { loadPluginUi, type Guard } from "../plugins/views";
import { ErrorBoundary } from "./ErrorBoundary";

/** Draws a built-in plugin's component inside its own error boundary (see `Guard`). */
export const guardPlugin: Guard = <P extends object>(View: ComponentType<P>, close?: (props: P) => () => void) =>
  function PluginGuard(props: P) {
    return (
      <ErrorBoundary scope="plugin" onClose={close?.(props)}>
        <View {...props} />
      </ErrorBoundary>
    );
  };

export const loadPluginWindows = () => loadPluginUi(guardPlugin, api.log);
