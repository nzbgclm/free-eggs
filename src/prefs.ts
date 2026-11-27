import { ref } from "vue";

/// 账号 ID 默认脱敏；设置窗口与主窗口共享 localStorage，跨窗口用 storage 事件同步。
const MASK_KEY = "freeeggs.maskAccountIds";

const saved = localStorage.getItem(MASK_KEY);
export const maskAccountIds = ref(saved !== "0");

export function setMaskAccountIds(value: boolean) {
  maskAccountIds.value = value;
  localStorage.setItem(MASK_KEY, value ? "1" : "0");
}

window.addEventListener("storage", (event) => {
  if (event.key === MASK_KEY) {
    maskAccountIds.value = event.newValue !== "0";
  }
});

/// 只保留前 4 后 4，短 ID 全遮。
export function maskId(id: string) {
  if (!maskAccountIds.value) return id;
  if (id.length <= 8) return "****";
  return `${id.slice(0, 4)}…${id.slice(-4)}`;
}
