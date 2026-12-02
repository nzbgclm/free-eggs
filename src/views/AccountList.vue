<script setup lang="ts">
import { computed, reactive, ref } from "vue";
import {
  type AccountView,
  type CheckinState,
  type CheckinView,
} from "../api";
import { maskId } from "../prefs";
import workbuddyIcon from "../assets/workbuddy.png";
import codeartsIcon from "../assets/codearts.png";
import doubaoIcon from "../assets/doubao.png";
import raccoonIcon from "../assets/raccoon.png";

const props = defineProps<{
  accounts: AccountView[];
  statuses: Record<string, CheckinState>;
  claiming: Set<string>;
  refreshing?: boolean;
  claimingAll?: boolean;
  travelingAll?: boolean;
  hideAdd?: boolean;
}>();
const emit = defineEmits<{
  (e: "add"): void;
  (e: "refresh"): void;
  (e: "claim-all"): void;
  (e: "travel-all"): void;
  (e: "reauth", uid: string): void;
  (e: "travel", account: AccountView): void;
  (e: "toggle", account: AccountView): void;
  (e: "remove", account: AccountView): void;
  (e: "note", uid: string, note: string | null): void;
  (e: "claim", account: AccountView): void;
  (e: "refresh-status", uid: string): void;
}>();

const PROVIDER_ORDER = ["workbuddy", "codearts", "doubao", "raccoon"];
const PROVIDER_NAMES: Record<string, string> = {
  workbuddy: "WorkBuddy",
  codearts: "CodeArts",
  doubao: "豆包",
  raccoon: "商汤小浣熊",
};

function providerName(provider: string) {
  return PROVIDER_NAMES[provider] ?? provider;
}

const PROVIDER_ICONS: Record<string, string> = {
  workbuddy: workbuddyIcon,
  codearts: codeartsIcon,
  doubao: doubaoIcon,
  raccoon: raccoonIcon,
};

function providerIcon(provider: string) {
  return PROVIDER_ICONS[provider] ?? "";
}

const expandedProviders = reactive(new Set<string>());

function isExpanded(provider: string) {
  return expandedProviders.has(provider);
}

function toggleProvider(provider: string, count: number) {
  if (count < 1) return;
  if (expandedProviders.has(provider)) {
    expandedProviders.delete(provider);
  } else {
    expandedProviders.add(provider);
  }
}

function visibleAccounts(group: { provider: string; accounts: AccountView[] }) {
  return isExpanded(group.provider) ? group.accounts : [];
}

function providerSub(group: { provider: string; accounts: AccountView[] }) {
  let sum = 0;
  let known = false;
  for (const account of group.accounts) {
    const status = props.statuses[account.uid];
    const remaining = status?.state === "ready" ? status.view.remainingCredits : null;
    if (typeof remaining === "number") {
      sum += remaining;
      known = true;
    }
  }
  return known ? `总剩余 ${formatCredits(sum)}` : `${group.accounts.length} 个账号`;
}

function providerSummary(group: { provider: string; accounts: AccountView[] }) {
  const done = group.accounts.filter((account) => {
    const status = props.statuses[account.uid];
    return status?.state === "ready" && status.view.checkedIn;
  }).length;
  return `${done}/${group.accounts.length} 已签到`;
}

const progress = computed(() => {
  const enabled = props.accounts.filter((account) => account.enabled);
  const done = enabled.filter((account) => {
    const status = props.statuses[account.uid];
    return status?.state === "ready" && status.view.checkedIn;
  }).length;
  return {
    done,
    total: enabled.length,
    pct: enabled.length ? done / enabled.length : 0,
  };
});

const allCheckedIn = computed(
  () => progress.value.total > 0 && progress.value.done === progress.value.total,
);
const RING_LENGTH = 138;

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

function formatCredits(value: number): string {
  const rounded = Math.round(value * 100) / 100;
  if (Number.isInteger(rounded)) return String(rounded);
  return rounded.toFixed(2).replace(/0+$/, "").replace(/\.$/, "");
}

function joinMeta(parts: string[]): string {
  return parts.filter(Boolean).join(" · ");
}

function statusMeta(uid: string): string {
  const view = readyView(uid);
  if (!view) return "";
  const remaining =
    view.remainingCredits != null ? `剩余 ${formatCredits(view.remainingCredits)}` : "";
  if (view.checkedIn) {
    const today = view.todayCredit > 0 ? `今日 +${view.todayCredit}` : "";
    return joinMeta([today, remaining]);
  }
  if (!view.active) {
    return `活动时间 ${view.startTime} ~ ${view.endTime}`;
  }
  return joinMeta([`今日可得 +${view.dailyCredit}`, remaining]);
}

function claimLabel(uid: string): string {
  const view = readyView(uid);
  if (!view) return "立即签到";
  if (view.checkedIn) return "已签到";
  if (!view.active) return "未开放";
  if (props.claiming.has(uid)) return "签到中…";
  return "立即签到";
}

function showClaim(uid: string): boolean {
  const view = readyView(uid);
  if (!view) return false;
  return props.claiming.has(uid) || (view.active && !view.checkedIn);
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
  const bits = [account.nickname || "未命名账号", maskId(account.uid), account.domain || "域名未知"];
  bits.push(expiryText(account));
  if (account.last_refresh_at) bits.push(`授权于 ${dateText(account.last_refresh_at)}`);
  return bits.join(" · ");
}
</script>

<template>
  <section class="panel">
    <header class="bar">
      <div
        v-if="progress.total > 0"
        class="progress"
        :class="{ complete: allCheckedIn }"
        :title="`今日已签到 ${progress.done}/${progress.total}`"
      >
        <svg viewBox="0 0 56 56" width="56" height="56" aria-hidden="true">
          <circle class="ring-track" cx="28" cy="28" r="22" />
          <circle
            class="ring-fill"
            cx="28"
            cy="28"
            r="22"
            :stroke-dasharray="RING_LENGTH"
            :stroke-dashoffset="RING_LENGTH * (1 - progress.pct)"
          />
        </svg>
        <span class="progress-text">{{ progress.done }}/{{ progress.total }}</span>
      </div>
      <div class="add-row">
        <span v-if="allCheckedIn && !props.claimingAll" class="all-done">
          🎉 已全部领取成功
        </span>
        <button
          v-if="props.accounts.length > 0"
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
          v-if="props.accounts.length > 0 && !allCheckedIn"
          class="primary alt"
          :disabled="props.claimingAll"
          @click="emit('claim-all')"
        >
          {{ props.claimingAll ? "签到中…" : "一键签到" }}
        </button>
        <button v-if="!props.hideAdd" class="primary" @click="emit('add')">
          <span class="plus">+</span> 添加账号
        </button>
      </div>
    </header>

    <div v-if="props.accounts.length === 0" class="empty">
      <div class="empty-art">◎</div>
      <h2>还没有账号</h2>
      <div v-if="!props.hideAdd" class="add-row">
        <button class="primary" @click="emit('add')">添加账号</button>
      </div>
    </div>

    <div v-else class="groups">
      <section
        v-for="group in groups"
        :key="group.provider"
        class="group"
        :class="{ expanded: isExpanded(group.provider) }"
      >
        <button
          class="group-head"
          type="button"
          :aria-expanded="isExpanded(group.provider)"
          @click="toggleProvider(group.provider, group.accounts.length)"
        >
          <img
            class="provider-icon"
            :src="providerIcon(group.provider)"
            :alt="providerName(group.provider)"
          />
          <span class="provider-copy">
            <strong class="provider-name">{{ providerName(group.provider) }}</strong>
            <span class="provider-sub">{{ providerSub(group) }}</span>
          </span>
          <button
            v-if="group.provider === 'workbuddy'"
            class="travel-all-btn"
            type="button"
            :disabled="props.travelingAll"
            title="一键派出所有可出发的宠物；已归来的会先领取奖励再派出"
            @click.stop="emit('travel-all')"
          >
            {{ props.travelingAll ? "派出中…" : "一键派出" }}
          </button>
          <span class="provider-summary">{{ providerSummary(group) }}</span>
          <svg
            v-if="group.accounts.length > 0"
            class="chevron"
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
            <polyline points="6 9 12 15 18 9" />
          </svg>
        </button>
        <div
          class="collapse"
          :class="{ open: isExpanded(group.provider) }"
          :inert="!isExpanded(group.provider)"
        >
          <ul class="list">
      <li
        v-for="account in visibleAccounts(group)"
        :key="`${account.provider}:${account.uid}`"
        class="row"
        :class="{ disabled: !account.enabled }"
        :title="detailTitle(account)"
      >
        <div class="main">
          <div class="line1">
            <strong>{{ account.nickname || "未命名账号" }}</strong>
            <span v-if="expiryClass(account) !== 'ok'" class="tag warn">
              {{ expiryText(account) }}
            </span>
          </div>

          <div v-if="editingUid === account.uid || account.note" class="line3">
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
              {{ account.note }}
            </button>
          </div>

          <div class="checkin">
          <template v-if="statusOf(account.uid).state === 'loading'">
            <span class="pulse" aria-hidden="true"></span>
            <span class="status-text">查询今日状态…</span>
          </template>
          <template v-else-if="statusOf(account.uid).state === 'disabled'">
            <span class="tag off">已停用</span>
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
            v-if="showClaim(account.uid)"
            class="claim"
            :disabled="claimDisabled(account.uid)"
            @click="emit('claim', account)"
          >
            {{ claimLabel(account.uid) }}
          </button>
          <button
            v-if="account.provider === 'workbuddy'"
            title="让学院喵出门旅行，回来领取积分"
            @click="emit('travel', account)"
          >
            宠物旅行
          </button>
          <button
            title="重新登录该账号，刷新授权凭证；账号设置与备注保留"
            @click="emit('reauth', account.uid)"
          >
            重新授权
          </button>
          <button
            :title="
              account.enabled
                ? '暂停该账号的签到；账号与凭证保留，可随时启用'
                : '恢复该账号的签到'
            "
            @click="emit('toggle', account)"
          >
            {{ account.enabled ? "停用" : "启用" }}
          </button>
          <button
            class="danger"
            title="删除账号与本机凭证；不可撤销，需重新登录才能添加"
            @click="askRemove(account)"
          >
            {{ confirmingUid === account.uid ? "确认删除？" : "删除" }}
          </button>
        </div>
      </li>
          </ul>
        </div>
      </section>
    </div>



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
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  margin-bottom: 18px;
}

.progress {
  position: relative;
  width: 112px;
  height: 112px;
  flex: none;
  display: grid;
  place-items: center;
}

.progress svg {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  transform: rotate(-90deg);
}

.ring-track {
  fill: none;
  stroke: var(--line);
  stroke-width: 5;
}

.ring-fill {
  fill: none;
  stroke: var(--accent);
  stroke-width: 5;
  stroke-linecap: round;
  transition: stroke-dashoffset 260ms ease;
}

.progress.complete .ring-fill {
  stroke: #2f9e5f;
}

.progress-text {
  font-size: 22px;
  font-weight: 700;
  color: var(--text-2);
  user-select: none;
}

.all-done {
  align-self: center;
  font-size: 12.5px;
  font-weight: 600;
  color: #2f9e5f;
  white-space: nowrap;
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
  align-items: center;
  justify-content: flex-end;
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
  border: 1px solid var(--line);
  border-radius: 16px;
  background: var(--panel);
  overflow: hidden;
}

.group-head {
  -webkit-tap-highlight-color: transparent;
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 12px 14px;
  border: 0;
  background: transparent;
  color: inherit;
  text-align: left;
  cursor: pointer;
}

@media (hover: hover) and (pointer: fine) {
  .group-head:hover {
    background: var(--row-hover);
  }
}

.group-head:active {
  background: var(--soft);
}

.provider-icon {
  width: 38px;
  height: 38px;
  flex: none;
  border-radius: 10px;
  object-fit: cover;
}

.provider-copy {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}

.provider-name {
  font-size: 14px;
  font-weight: 600;
  letter-spacing: 0.01em;
}

.provider-sub {
  font-size: 11.5px;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}

.provider-summary {
  margin-left: auto;
  font-size: 12px;
  color: var(--muted);
  white-space: nowrap;
}

.travel-all-btn {
  flex: none;
  margin-left: auto;
  border: 1px solid var(--line-strong);
  background: var(--panel);
  color: var(--text);
  font-size: 12px;
  font-weight: 600;
  padding: 5px 12px;
  border-radius: 8px;
  cursor: pointer;
  white-space: nowrap;
}

.travel-all-btn + .provider-summary {
  margin-left: 8px;
}

@media (hover: hover) and (pointer: fine) {
  .travel-all-btn:hover:not(:disabled) {
    background: var(--hover);
  }
}

.travel-all-btn:disabled {
  cursor: default;
  opacity: 0.6;
}

.chevron {
  flex: none;
  color: var(--muted);
  transition: transform 0.26s cubic-bezier(0.32, 0.72, 0, 1);
}

.group.expanded .chevron {
  transform: rotate(180deg);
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

.collapse {
  display: grid;
  grid-template-rows: 0fr;
  opacity: 0;
  transition:
    grid-template-rows 0.26s cubic-bezier(0.32, 0.72, 0, 1),
    opacity 0.2s ease;
}

.collapse.open {
  grid-template-rows: 1fr;
  opacity: 1;
}

.collapse > .list {
  min-height: 0;
  overflow: hidden;
}

.list {
  list-style: none;
  margin: 0;
  padding: 0;
  border: 0;
  border-top: 1px solid var(--line);
  border-radius: 0;
  background: transparent;
  overflow: hidden;
}

.row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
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

.row.disabled .line1 strong {
  color: var(--muted);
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
  color: var(--accent);
  background: rgba(47, 111, 237, 0.12);
  border-color: rgba(47, 111, 237, 0.3);
}

.badge.done {
  color: #1f7a48;
  background: rgba(39, 166, 95, 0.12);
  border-color: rgba(39, 166, 95, 0.3);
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

@media (max-width: 720px) {
  .bar {
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
  }

  .add-row {
    flex: 1;
    min-width: 0;
    justify-content: flex-start;
  }

  .row {
    grid-template-columns: minmax(0, 1fr);
    align-items: start;
    gap: 10px 12px;
    padding: 14px 12px;
  }

  .actions {
    grid-column: 1 / -1;
    justify-content: flex-start;
  }

  .actions .claim {
    order: -1;
  }
}

/*
 * 触摸设备上 :hover 会一直粘在最后点过的元素上，导致按钮看起来“加粗/变色”。
 * 这些悬停效果只在有鼠标的设备上生效。
 */
@media (hover: none) {
  .row:hover {
    background: transparent;
  }

  .icon-btn:hover:not(:disabled) {
    color: var(--muted);
    border-color: var(--line);
  }

  .actions button:hover {
    background: transparent;
    color: var(--muted);
    border-color: transparent;
  }

  .actions .danger:hover {
    color: var(--muted);
    border-color: transparent;
    background: transparent;
  }

  .actions .claim:hover:not(:disabled) {
    background: var(--accent);
  }

  .primary:hover {
    background: var(--accent);
  }

  .primary.alt:hover {
    background: var(--panel);
  }

  .note:hover {
    color: var(--muted);
  }

  .mini:hover {
    background: transparent;
  }
}
</style>
