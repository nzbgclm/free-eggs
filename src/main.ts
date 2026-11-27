import { createApp } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App.vue";
import SettingsPage from "./views/SettingsPage.vue";

let label = "";
try {
  label = getCurrentWindow().label;
} catch {
  // 浏览器预览没有 Tauri 上下文，按主窗口处理。
}

createApp(label === "settings" ? SettingsPage : App).mount("#app");
