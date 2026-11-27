<script setup lang="ts">
import { computed, ref } from "vue";
import {
  api,
  type AccountView,
  type CheckinState,
  type CheckinView,
  type ScheduleStatus,
  type SignLogEntry,
} from "../api";

const props = defineProps<{
  accounts: AccountView[];
  statuses: Record<string, CheckinState>;
  claiming: Set<string>;
  refreshing?: boolean;
  claimingAll?: boolean;
  schedule?: ScheduleStatus | null;
}>();
const emit = defineEmits<{
  (e: "add"): void;
  (e: "refresh"): void;
  (e: "claim-all"): void;
  (e: "toggle-schedule"): void;
  (e: "reauth", uid: string): void;
  (e: "toggle", account: AccountView): void;
  (e: "remove", account: AccountView): void;
  (e: "note", uid: string, note: string | null): void;
  (e: "claim", account: AccountView): void;
  (e: "refresh-status", uid: string): void;
}>();

const logsOpen = ref(false);
const logsLoading = ref(false);
const logs = ref<SignLogEntry[]>([]);
const logsError = ref("");

const OUTCOME_LABELS: Record<string, string> = {
  success: "签到成功",
  already: "今日已签",
  inactive: "活动未开放",
  auth_expired: "需重新授权",
  rate_limited: "触发限流",
  network_error: "网络错误",
  failed: "失败",
};

async function openLogs() {
  logsOpen.value = true;
  logsLoading.value = true;
  logsError.value = "";
  try {
    logs.value = await api.listSignLogs(200);
  } catch (err) {
    logsError.value = String(err);
  } finally {
    logsLoading.value = false;
  }
}

function logTime(ms: number) {
  return new Date(ms).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

const PROVIDER_ORDER = ["workbuddy", "codearts"];
const PROVIDER_NAMES: Record<string, string> = {
  workbuddy: "WorkBuddy",
  codearts: "CodeArts",
};

function providerName(provider: string) {
  return PROVIDER_NAMES[provider] ?? provider;
}

const groups = computed(() => {
  const buckets = new Map<string, AccountView[]>();
  for (const account of props.accounts) {
    const list = buckets.get(account.provider) ?? [];
    list.push(account);
    buckets.set(account.provider, list);
  }
  const rank = (provider: string) => {
    const index = PROVIDER_ORDER.indexOf(provider);
    return index === -1 ? PROVIDER_ORDER.length : index;
  };
  return [...buckets.entries()]
    .sort(([a], [b]) => rank(a) - rank(b))
    .map(([provider, accounts]) => ({ provider, accounts }));
});

function statusOf(uid: string): CheckinState {
  return props.statuses[uid] ?? { state: "loading" };
}

function readyView(uid: string): CheckinView | null {
  const status = statusOf(uid);
  return status.state === "ready" ? status.view : null;
}

function statusMessage(uid: string): string {
  const status = statusOf(uid);
  return status.state === "auth" || status.state === "error" ? status.message : "";
}

function statusLabel(uid: string): string {
  const view = readyView(uid);
  if (!view) return "";
  if (view.checkedIn) return "今日已签到";
  if (!view.active) return "活动未开放";
  return "今日未签到";
}

function statusClass(uid: string): string {
  const view = readyView(uid);
  if (!view) return "";
  if (view.checkedIn) return "done";
  if (!view.active) return "idle";
  return "open";
}

function statusMeta(uid: string): string {
  const view = readyView(uid);
  if (!view) return "";
  if (view.checkedIn) {
    const today = view.todayCredit > 0 ? ` · 今日 +${view.todayCredit}` : "";
    return `连续 ${view.streakDays} 天${today}`;
  }
  if (!view.active) {
    return `活动时间 ${view.startTime} ~ ${view.endTime}`;
  }
  return `连续 ${view.streakDays} 天 · 今日可得 +${view.dailyCredit}`;
}

function claimLabel(uid: string): string {
  const view = readyView(uid);
  if (!view) return "立即签到";
  if (view.checkedIn) return "已签到";
  if (!view.active) return "未开放";
  if (props.claiming.has(uid)) return "签到中…";
  return "立即签到";
}

function claimDisabled(uid: string): boolean {
  const view = readyView(uid);
  if (!view || view.checkedIn || !view.active) return true;
  return props.claiming.has(uid);
}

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

function detailTitle(account: AccountView) {
  const bits = [account.nickname || "未命名账号", account.uid, account.domain || "域名未知"];
  bits.push(expiryText(account));
  if (account.last_refresh_at) bits.push(`授权于 ${dateText(account.last_refresh_at)}`);
  return bits.join(" · ");
}
</script>

<template>
  <section class="panel">
    <header class="bar">
      <div>
        <h1>账号</h1>
        <p>{{ props.accounts.length }} 个账号 · 凭证只保存在本机</p>
      </div>
      <div class="add-row">
        <button
          class="icon-btn"
          :class="{ spinning: props.refreshing }"
          :disabled="props.refreshing"
          title="刷新账号与签到状态"
          aria-label="刷新"
          @click="emit('refresh')"
        >
          <svg
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
        </button>
        <button
          class="primary alt"
          :disabled="props.claimingAll"
          @click="emit('claim-all')"
        >
          {{ props.claimingAll ? "签到中…" : "一键签到" }}
        </button>
        <button class="primary" @click="emit('add')">
          <span class="plus">+</span> 添加账号
        </button>
      </div>
    </header>

    <div v-if="props.accounts.length === 0" class="empty">
      <div class="empty-art">◎</div>
      <h2>还没有账号</h2>
      <p>在浏览器里登录任一家账号即可添加；App 不会读取客户端数据目录。</p>
      <div class="add-row">
        <button class="primary" @click="emit('add')">添加账号</button>
      </div>
    </div>

    <div v-else class="groups">
      <section v-for="group in groups" :key="group.provider" class="group">
        <header class="group-head">
          <span class="provider-name">{{ providerName(group.provider) }}</span>
          <span class="provider-count">{{ group.accounts.length }} 个账号</span>
        </header>
        <ul class="list">
      <li
        v-for="account in group.accounts"
        :key="`${account.provider}:${account.uid}`"
        class="row"
        :class="{ disabled: !account.enabled }"
        :title="detailTitle(account)"
      >
        <div class="avatar" :style="{ background: hue(account.uid) }">
          {{ initial(account) }}
        </div>

        <div class="main">
          <div class="line1">
            <strong>{{ account.nickname || "未命名账号" }}</strong>
            <span v-if="!account.enabled" class="tag off">已停用</span>
            <span v-if="expiryClass(account) !== 'ok'" class="tag warn">
              {{ expiryText(account) }}
            </span>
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

          <div class="checkin">
          <template v-if="statusOf(account.uid).state === 'loading'">
            <span class="pulse" aria-hidden="true"></span>
            <span class="status-text">查询今日状态…</span>
          </template>
          <template v-else-if="statusOf(account.uid).state === 'disabled'">
            <span class="badge off">已停用</span>
          </template>
          <template v-else-if="statusOf(account.uid).state === 'auth'">
            <span class="badge auth">授权失效</span>
            <span class="status-text">{{ statusMessage(account.uid) }}</span>
          </template>
          <template v-else-if="statusOf(account.uid).state === 'error'">
            <span class="badge err">状态获取失败</span>
            <span class="status-text">{{ statusMessage(account.uid) }}</span>
            <button class="mini" @click="emit('refresh-status', account.uid)">重试</button>
          </template>
          <template v-else-if="readyView(account.uid)">
            <span class="badge" :class="statusClass(account.uid)">
              {{ statusLabel(account.uid) }}
            </span>
            <span class="status-text">{{ statusMeta(account.uid) }}</span>
          </template>
          </div>
        </div>

        <div class="actions">
          <button
            v-if="readyView(account.uid)"
            class="claim"
            :disabled="claimDisabled(account.uid)"
            @click="emit('claim', account)"
          >
            {{ claimLabel(account.uid) }}
          </button>
          <button @click="emit('reauth', account.uid)">重新授权</button>
          <button @click="emit('toggle', account)">{{ account.enabled ? "停用" : "启用" }}</button>
          <button class="danger" @click="askRemove(account)">
            {{ confirmingUid === account.uid ? "确认删除？" : "删除" }}
          </button>
        </div>
      </li>
        </ul>
      </section>
    </div>

    <footer class="foot">
      <div class="auto-row">
        <button
          class="switch"
          :class="{ on: props.schedule?.installed }"
          role="switch"
          :aria-checked="Boolean(props.schedule?.installed)"
          @click="emit('toggle-schedule')"
        >
          <span class="knob"></span>
        </button>
        <div class="auto-text">
          <strong>每日自动签到</strong>
          <span v-if="props.schedule?.installed">已开启 · 06:00 / 07:30 / 09:00</span>
          <span v-else>关闭 · 只能手动签到</span>
        </div>
      </div>
      <button class="mini logs-btn" @click="openLogs">签到日志</button>
    </footer>

    <div v-if="logsOpen" class="overlay" @click.self="logsOpen = false">
      <div class="modal">
        <header class="modal-head">
          <h2>签到日志</h2>
          <button class="close" aria-label="关闭" @click="logsOpen = false">×</button>
        </header>
        <p v-if="logsLoading" class="modal-hint">读取中…</p>
        <p v-else-if="logsError" class="modal-hint err">{{ logsError }}</p>
        <p v-else-if="logs.length === 0" class="modal-hint">
          还没有自动签到的记录。开启每日自动签到后，结果会写在这里。
        </p>
        <ul v-else class="log-list">
          <li v-for="(entry, index) in [...logs].reverse()" :key="index" class="log-row">
            <span class="log-time">{{ logTime(entry.at) }}</span>
            <span class="log-name">{{ entry.nickname || entry.uid.slice(0, 8) }}</span>
            <span class="log-provider">{{ providerName(entry.provider) }}</span>
            <span class="tag" :class="'outcome-' + entry.outcome">
              {{ OUTCOME_LABELS[entry.outcome] ?? entry.outcome }}
            </span>
            <span v-if="entry.credit > 0" class="log-credit">+{{ entry.credit }}</span>
          </li>
        </ul>
      </div>
    </div>
  </section>
</template>

<style scoped>
.foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: auto;
  padding-top: 16px;
  border-top: 1px solid var(--line);
}

.auto-row {
  display: flex;
  align-items: center;
  gap: 10px;
}

.auto-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 11.5px;
  color: var(--muted);
}

.auto-text strong {
  font-size: 12.5px;
  color: var(--text);
}

.switch {
  width: 38px;
  height: 22px;
  border-radius: 11px;
  border: 1px solid var(--line-strong);
  background: var(--soft);
  padding: 2px;
  cursor: pointer;
  display: flex;
  align-items: center;
  transition: background 0.15s ease;
}

.switch .knob {
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: var(--muted);
  transition: transform 0.15s ease, background 0.15s ease;
}

.switch.on {
  background: var(--accent);
  border-color: var(--accent);
}

.switch.on .knob {
  transform: translateX(16px);
  background: #fff;
}

.logs-btn {
  font-size: 12px;
}

.overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.45);
  display: grid;
  place-items: center;
  padding: 24px;
  z-index: 20;
}

.modal {
  width: min(520px, 100%);
  max-height: 70vh;
  display: flex;
  flex-direction: column;
  background: var(--panel);
  border: 1px solid var(--line-strong);
  border-radius: 14px;
  padding: 18px 20px;
  box-shadow: 0 18px 50px rgba(0, 0, 0, 0.35);
}

.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 10px;
}

.modal-head h2 {
  font-size: 15px;
  margin: 0;
}

.close {
  border: 0;
  background: transparent;
  color: var(--muted);
  font-size: 20px;
  cursor: pointer;
  line-height: 1;
}

.modal-hint {
  color: var(--muted);
  font-size: 12.5px;
  margin: 12px 0;
}

.log-list {
  list-style: none;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
}

.log-row {
  display: grid;
  grid-template-columns: 92px 1fr 74px auto auto;
  gap: 8px;
  align-items: center;
  padding: 8px 0;
  border-bottom: 1px solid var(--line);
  font-size: 12px;
}

.log-time {
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}

.log-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.log-provider {
  color: var(--muted);
}

.log-credit {
  color: var(--ok);
  font-weight: 600;
}

.outcome-success { color: var(--ok); border-color: var(--ok); }
.outcome-already { color: var(--muted); }
.outcome-auth_expired { color: var(--warn); border-color: var(--warn); }
.outcome-failed, .outcome-network_error { color: var(--danger); border-color: var(--danger); }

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

.primary.alt {
  background: var(--panel);
  color: var(--text);
  border: 1px solid var(--line-strong);
  box-shadow: none;
}

.primary.alt:hover {
  background: var(--hover);
}

.icon-btn {
  width: 34px;
  height: 34px;
  display: grid;
  place-items: center;
  border: 1px solid var(--line);
  border-radius: 9px;
  background: var(--surface);
  color: var(--muted);
  cursor: pointer;
}

.icon-btn:hover:not(:disabled) {
  color: var(--text);
  border-color: var(--brand);
}

.icon-btn:disabled {
  cursor: default;
  opacity: 0.7;
}

.icon-btn.spinning svg {
  animation: spin 0.9s linear infinite;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

.add-row {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

.groups {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.group {
  display: flex;
  flex-direction: column;
  gap: 7px;
}

.group-head {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 0 4px;
}

.provider-name {
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.01em;
}

.provider-count {
  font-size: 11.5px;
  color: var(--muted);
}

.ghost-add {
  margin-left: auto;
  border: 1px solid transparent;
  background: transparent;
  color: var(--muted);
  font-size: 11.5px;
  padding: 3px 7px;
  border-radius: 7px;
  cursor: pointer;
}

.ghost-add:hover {
  color: var(--text);
  border-color: var(--line);
  background: var(--soft);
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

.tag.warn {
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
  align-items: center;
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
.checkin {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 8px;
  min-height: 24px;
}

.badge {
  flex: none;
  font-size: 11px;
  line-height: 1;
  padding: 4px 8px;
  border-radius: 999px;
  border: 1px solid var(--line);
  background: var(--soft);
  color: var(--muted);
  user-select: none;
}

.badge.open {
  color: #1f7a48;
  background: rgba(39, 166, 95, 0.12);
  border-color: rgba(39, 166, 95, 0.3);
}

.badge.done {
  color: var(--accent);
  background: rgba(47, 111, 237, 0.12);
  border-color: rgba(47, 111, 237, 0.3);
}

.badge.idle {
  color: #9a6a16;
  background: rgba(196, 138, 32, 0.12);
  border-color: rgba(196, 138, 32, 0.3);
}

.badge.auth,
.badge.err {
  color: #c0393f;
  background: rgba(208, 69, 76, 0.1);
  border-color: rgba(208, 69, 76, 0.26);
}

.badge.off {
  color: var(--muted);
}

.status-text {
  font-size: 11.5px;
  color: var(--muted);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.actions .claim {
  margin-right: 6px;
  flex: none;
  border: 0;
  border-radius: 8px;
  padding: 6px 12px;
  font-size: 12px;
  font-weight: 600;
  color: #fff;
  background: var(--accent);
  cursor: pointer;
  white-space: nowrap;
}

.actions .claim:hover:not(:disabled) {
  background: var(--accent-hover);
}

.actions .claim:disabled {
  cursor: default;
  color: var(--muted);
  background: var(--soft);
  border: 1px solid var(--line);
}

.mini {
  flex: none;
  border: 0;
  background: transparent;
  color: var(--accent);
  font-size: 11.5px;
  padding: 2px 4px;
  border-radius: 5px;
  cursor: pointer;
}

.mini:hover {
  background: var(--soft);
}

.pulse {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--muted);
  animation: pulse 1.1s ease-in-out infinite;
}

@keyframes pulse {
  50% {
    opacity: 0.3;
  }
}
</style>