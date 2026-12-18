import { mount } from "svelte";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App.svelte";
import SkinEditorWindow from "./SkinEditorWindow.svelte";
import "./app.css";
import "./skin-chrome.css";

const target = document.getElementById("app");
if (!target) {
  throw new Error("#app mount point not found");
}

let isSkinEditorWindow = false;
try {
  isSkinEditorWindow = getCurrentWindow().label === "skin-editor";
} catch {
  // Browser-only dev preview: no Tauri window metadata.
}

if (isSkinEditorWindow) {
  document.documentElement.classList.add("skin-editor-window");
  mount(SkinEditorWindow, { target });
} else {
  mount(App, { target });
}
