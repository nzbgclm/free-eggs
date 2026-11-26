<script setup lang="ts">
import { ref } from "vue";
import type { AccountView } from "../api";

const props = defineProps<{ accounts: AccountView[] }>();
const emit = defineEmits<{
  (e: "add"): void;
  (e: "reauth", uid: string): void;
  (e: "toggle", account: AccountView): void;
  (e: "remove", account: AccountView): void;
  (e: "note", uid: string, note: string | null): void;
}>();

const editingUid = ref<string | null>(null);
const draft = ref("");
const confirmingUid = ref<string | null>(null);
let confirmTimer: number | undefined;

const vFocus = {
  mounted: (el: HTMLElement) => el.focus(),
};

function startEdit(account: AccountView) {
  editingUid.value = account.uid;
  draft.value = account.note ?? "";
}

function saveNote(account: AccountView) {
  if (editingUid.value !== account.uid) return;
  const value = draft.value.trim();
  emit("note", account.uid, value ? value : null);
  editingUid.value = null;
}

function cancelEdit() {
  editingUid.value = null;
}

function askRemove(account: AccountView) {
  if (confirmingUid.value === account.uid) {
    confirmingUid.value = null;
    if (confirmTimer !== undefined) window.clearTimeout(confirmTimer);
    emit("remove", account);
    return;
  }
  confirmingUid.value = account.uid;
  if (confirmTimer !== undefined) window.clearTimeout(confirmTimer);
  confirmTimer = window.setTimeout(() => {
    if (confirmingUid.value === account.uid) confirmingUid.value = null;
  }, 3200);
}

function shortUid(uid: string) {
  return uid.length > 14 ? `${uid.slice(0, 8)}…${uid.slice(-4)}` : uid;
}

function initial(account: AccountView) {
  return (account.nickname || account.domain || "?").slice(0, 1).toUpperCase();
}

function hue(uid: string) {
  let h = 0;
  for (const ch of uid) h = (h * 31 + ch.charCodeAt(0)) % 360;
  return `hsl(${h} 58% 46%)`;
}

function dateText(ms?: number | null) {
  if (!ms) return "";
  return new Date(ms).toLocaleDateString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  });
}

function expiryText(account: AccountView) {
  if (!account.has_credential) return "无凭证";
  if (!account.token_expires_at) return "已授权";
  if (account.token_expires_at < Date.now()) {
    return account.refresh_expires_at && account.refresh_expires_at < Date.now()
      ? "凭证已过期，需重新授权"
      : "access token 已过期（待续期）";
  }
  return `有效至 ${dateText(account.token_expires_at)}`;
}

function expiryClass(account: AccountView) {
  if (!account.has_credential) return "expired";
  if (account.token_expires_at && account.token_expires_at < Date.now()) {
    return account.refresh_expires_at && account.refresh_expires_at < Date.now()
      ? "expired"
      : "stale";
  }
  return "ok";
}
</script>

<template>
  <section class="panel">
    <header class="bar">
      <div>
        <h1>账号</h1>
        <p>{{ props.accounts.length }} 个账号 · 凭证只存放在系统钥匙串</p>
      </div>
      <button class="primary" @click="emit('add')">
        <span class="plus">+</span> 添加账号
      </button>
    </header>

    <div v-if="props.accounts.length === 0" class="empty">
      <div class="empty-art">◎</div>
      <h2>还没有账号</h2>
      <p>点「添加账号」，在浏览器里登录 WorkBuddy。App 不会读取客户端数据目录。</p>
      <button class="primary" @click="emit('add')">添加第一个账号</button>
    </div>

    <ul v-else class="list">
      <li
        v-for="account in props.accounts"
        :key="account.uid"
        class="row"
        :class="{ disabled: !account.enabled }"
      >
        <div class="avatar" :style="{ background: hue(account.uid) }">
          {{ initial(account) }}
        </div>

        <div class="main">
          <div class="line1">
            <strong>{{ account.nickname || "未命名账号" }}</strong>
            <span class="tag">{{ account.domain || "域名未知" }}</span>
            <span v-if="!account.enabled" class="tag off">已停用</span>
          </div>

          <div class="line2">
            <span class="mono">{{ shortUid(account.uid) }}</span>
            <span class="sep">·</span>
            <span :class="['cred', expiryClass(account)]">{{ expiryText(account) }}</span>
            <template v-if="account.last_refresh_at">
              <span class="sep">·</span>
              <span>授权于 {{ dateText(account.last_refresh_at) }}</span>
            </template>
          </div>

          <div class="line3">
            <template v-if="editingUid === account.uid">
              <input
                v-model="draft"
                v-focus
                class="note-input"
                maxlength="40"
                placeholder="备注，例如：小号 / 团队号"
                @keydown.enter.prevent="saveNote(account)"
                @keydown.esc.prevent="cancelEdit"
                @blur="saveNote(account)"
              />
            </template>
            <button v-else class="note" title="点击编辑备注" @click="startEdit(account)">
              {{ account.note || "＋ 添加备注" }}
            </button>
          </div>
        </div>

        <div class="actions">
          <button @click="emit('reauth', account.uid)">重新授权</button>
          <button @click="emit('toggle', account)">{{ account.enabled ? "停用" : "启用" }}</button>
          <button class="danger" @click="askRemove(account)">
            {{ confirmingUid === account.uid ? "确认删除？" : "删除" }}
          </button>
        </div>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  min-height: 100%;
}

.bar {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 18px;
}

h1 {
  margin: 0;
  font-size: 24px;
  letter-spacing: -0.02em;
}

.bar p {
  margin: 5px 0 0;
  color: var(--muted);
  font-size: 12.5px;
}

.primary {
  border: 0;
  background: var(--accent);
  color: #fff;
  padding: 9px 15px;
  border-radius: 9px;
  font-size: 13px;
  font-weight: 600;
  cursor: pointer;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.16);
}

.primary:hover {
  background: var(--accent-hover);
}

.plus {
  font-weight: 500;
  margin-right: 2px;
}

.empty {
  margin: auto;
  text-align: center;
  padding: 48px 24px;
  max-width: 420px;
}

.empty-art {
  font-size: 40px;
  color: var(--line-strong);
  margin-bottom: 10px;
}

.empty h2 {
  margin: 0 0 6px;
  font-size: 17px;
}

.empty p {
  color: var(--muted);
  font-size: 13px;
  line-height: 1.6;
  margin: 0 0 18px;
}

.list {
  list-style: none;
  margin: 0;
  padding: 0;
  border: 1px solid var(--line);
  border-radius: 14px;
  background: var(--panel);
  overflow: hidden;
}

.row {
  display: grid;
  grid-template-columns: 42px minmax(0, 1fr) auto;
  gap: 14px;
  align-items: center;
  padding: 14px 16px;
  border-bottom: 1px solid var(--line);
}

.row:last-child {
  border-bottom: 0;
}

.row:hover {
  background: var(--row-hover);
}

.row.disabled .avatar {
  filter: grayscale(1);
  opacity: 0.55;
}

.row.disabled .line1 strong {
  color: var(--muted);
}

.avatar {
  width: 42px;
  height: 42px;
  border-radius: 12px;
  display: grid;
  place-items: center;
  color: #fff;
  font-size: 17px;
  font-weight: 600;
  user-select: none;
}

.main {
  min-width: 0;
}

.line1 {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.line1 strong {
  font-size: 14.5px;
  font-weight: 600;
}

.tag {
  font-size: 11px;
  color: var(--muted);
  background: var(--soft);
  border: 1px solid var(--line);
  padding: 1px 7px;
  border-radius: 999px;
}

.tag.off {
  color: #b4541e;
  border-color: rgba(180, 84, 30, 0.28);
  background: rgba(180, 84, 30, 0.08);
}

.line2 {
  margin-top: 4px;
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 11.5px;
  color: var(--muted);
}

.mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 11px;
}

.sep {
  opacity: 0.45;
}

.cred.ok {
  color: #2f9e5f;
}

.cred.stale {
  color: #b7791f;
}

.cred.expired {
  color: #d0454c;
}

.line3 {
  margin-top: 3px;
}

.note {
  border: 0;
  background: transparent;
  padding: 0;
  color: var(--muted);
  font-size: 12px;
  cursor: pointer;
  text-align: left;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.note:hover {
  color: var(--accent);
}

.note-input {
  width: 100%;
  max-width: 260px;
  font-size: 12px;
  padding: 4px 7px;
  border-radius: 7px;
  border: 1px solid var(--accent);
  background: var(--input);
  color: var(--text);
  outline: none;
}

.actions {
  display: flex;
  gap: 4px;
  flex-wrap: wrap;
  justify-content: flex-end;
}

.actions button {
  border: 1px solid transparent;
  background: transparent;
  color: var(--muted);
  font-size: 12px;
  padding: 6px 8px;
  border-radius: 7px;
  cursor: pointer;
  white-space: nowrap;
}

.actions button:hover {
  background: var(--soft);
  color: var(--text);
  border-color: var(--line);
}

.actions .danger:hover {
  color: #d0454c;
  border-color: rgba(208, 69, 76, 0.28);
  background: rgba(208, 69, 76, 0.06);
}
</style>