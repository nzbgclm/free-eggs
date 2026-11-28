<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  api,
  errorMessage,
  type AccountView,
  type TravelOverview,
  type TravelPlace,
} from "../api";

const props = defineProps<{ account: AccountView }>();
const emit = defineEmits<{ close: [] }>();

const loading = ref(true);
const error = ref("");
const notice = ref("");
const letterText = ref("");
const letterGuide = ref("");
const overview = ref<TravelOverview | null>(null);
const selected = ref<number | null>(null);
const busy = ref(false);

const now = ref(Date.now());
const serverDelta = ref(0);
let tick: number | undefined;
let autoRefresh: number | undefined;
let refreshedAtZero = false;

const status = computed(() => overview.value?.status ?? null);
const locations = computed<TravelPlace[]>(() => overview.value?.config.locations ?? []);
const state = computed(() => status.value?.state ?? "idle");
const buddy = computed(() => overview.value?.buddy ?? null);

const remaining = computed(() => {
  const current = status.value;
  if (!current || current.arrive_at <= 0) return 0;
  return Math.max(0, current.arrive_at * 1000 - (now.value + serverDelta.value));
});

const countdown = computed(() => formatDuration(remaining.value));
const arriveLabel = computed(() => {
  const current = status.value;
  if (!current || current.arrive_at <= 0) return "";
  const when = new Date(current.arrive_at * 1000);
  return `${when.getMonth() + 1} 月 ${when.getDate()} 日 ${two(when.getHours())}:${two(when.getMinutes())}`;
});

function two(value: number): string {
  return String(value).padStart(2, "0");
}

function formatDuration(ms: number): string {
  const total = Math.floor(ms / 1000);
  return `${two(Math.floor(total / 3600))}:${two(Math.floor((total % 3600) / 60))}:${two(total % 60)}`;
}

function formatCredit(value: number): string {
  const rounded = Math.round(value * 100) / 100;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(2);
}

function formatDate(ts: number): string {
  if (!ts) return "";
  const date = new Date(ts * 1000);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

function photoOf(place: TravelPlace): string {
  return place.preview_photos?.[0]?.url || place.cover_url || "";
}

async function load(): Promise<void> {
  loading.value = overview.value === null;
  error.value = "";
  try {
    const data = await api.workbuddyTravelOverview(props.account.uid);
    overview.value = data;
    if (data.status.server_now > 0) {
      serverDelta.value = data.status.server_now * 1000 - Date.now();
    }
    if (data.config.locations.length > 0) {
      const stillThere = data.config.locations.some((place) => place.id === selected.value);
      if (!stillThere) selected.value = data.config.locations[0]!.id;
    }
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    loading.value = false;
  }
}

async function depart(): Promise<void> {
  if (selected.value === null || busy.value) return;
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    const next = await api.workbuddyTravelDepart(props.account.uid, selected.value);
    if (overview.value) overview.value = { ...overview.value, status: next };
    refreshedAtZero = false;
    notice.value = "派出成功，等它带积分回来吧";
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    busy.value = false;
  }
}

async function claim(): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    const result = await api.workbuddyTravelClaim(props.account.uid);
    const data = result.data as
      | { letter?: { text?: string; guide_text?: string } }
      | null;
    letterText.value = data?.letter?.text?.trim() ?? "";
    letterGuide.value = data?.letter?.guide_text?.trim() ?? "";
    notice.value = result.credit > 0 ? `领取成功 +${formatCredit(result.credit)}` : "领取成功";
    await load();
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    busy.value = false;
  }
}

function close(): void {
  emit("close");
}

onMounted(() => {
  void load();
  tick = window.setInterval(() => {
    now.value = Date.now();
    if (state.value === "traveling" && remaining.value <= 0 && !refreshedAtZero) {
      refreshedAtZero = true;
      void load();
    }
  }, 1000);
  autoRefresh = window.setInterval(() => {
    if (state.value === "traveling") void load();
  }, 30000);
});

onBeforeUnmount(() => {
  if (tick) window.clearInterval(tick);
  if (autoRefresh) window.clearInterval(autoRefresh);
});
</script>

<template>
  <Teleport to="body">
    <div class="travel-overlay" @click.self="close">
      <section class="travel-modal" role="dialog" aria-label="宠物旅行">
        <header class="travel-head">
          <div>
            <h2>宠物旅行</h2>
            <p>让学院喵出门走走，回来会带回积分</p>
          </div>
          <button class="travel-close" type="button" aria-label="关闭" @click="close">×</button>
        </header>

        <div v-if="loading" class="travel-loading">正在询问学院喵的行程…</div>

        <template v-else>
          <div v-if="buddy" class="travel-friend">
            <img v-if="buddy.thumbnail_url || buddy.base_static_url" :src="buddy.thumbnail_url || buddy.base_static_url" alt="" />
            <div class="friend-text">
              <strong>{{ buddy.name }}</strong>
              <span>{{ buddy.rarity }} · {{ buddy.soul_desc }}</span>
            </div>
          </div>

          <div v-if="error" class="travel-error">{{ error }}</div>
          <div v-if="notice" class="travel-notice">{{ notice }}</div>

          <div v-if="letterText" class="travel-letter">
            <p v-if="letterGuide" class="letter-guide">{{ letterGuide }}</p>
            <p class="letter-text">{{ letterText }}</p>
          </div>

          <div v-if="status && state === 'traveling'" class="travel-state">
            <p class="state-title">
              {{ buddy?.name || "学院喵" }} 正在
              <strong>{{ status.location?.name || "旅途中" }}</strong>
            </p>
            <p class="travel-countdown">{{ countdown }}</p>
            <p class="state-sub">
              预计 {{ arriveLabel }} 回来
              <template v-if="status.reward_credit > 0"> · 带回 +{{ formatCredit(status.reward_credit) }}</template>
            </p>
            <p class="state-tip">这次旅行约 {{ status.duration_hours }} 小时，回来就能领奖</p>
          </div>

          <div v-else-if="status && state === 'arrived'" class="travel-state">
            <p class="state-title">{{ buddy?.name || "学院喵" }} 旅行回来了 🎒</p>
            <p class="state-sub">
              从 {{ status.location?.name || "远方" }} 带回
              <strong>+{{ formatCredit(status.reward_credit) }}</strong> 积分
            </p>
            <button class="primary travel-claim" type="button" :disabled="busy" @click="claim">
              {{ busy ? "领取中…" : `领取 +${formatCredit(status.reward_credit)}` }}
            </button>
          </div>

          <template v-else>
            <div v-if="status?.daily_limit_reached" class="travel-state">
              <p class="state-title">今天已经旅行过了</p>
              <p class="state-sub">明天再来，学院喵需要休息一下。</p>
            </div>

            <template v-else>
              <p class="travel-label">选择目的地</p>
              <div class="travel-places">
                <button
                  v-for="place in locations"
                  :key="place.id"
                  type="button"
                  class="place"
                  :class="{ active: selected === place.id }"
                  @click="selected = place.id"
                >
                  <span class="place-photo">
                    <img v-if="photoOf(place)" :src="photoOf(place)" alt="" loading="lazy" />
                    <span v-else class="place-blank">🐾</span>
                  </span>
                  <span class="place-name">{{ place.name }}</span>
                  <span class="place-meta">
                    {{ place.duration_hours_min }}–{{ place.duration_hours_max }} 小时
                    · +{{ formatCredit(place.reward_credit_min) }}–{{ formatCredit(place.reward_credit_max) }}
                  </span>
                </button>
              </div>
              <button class="primary travel-depart" type="button" :disabled="busy || selected === null" @click="depart">
                {{ busy ? "派出中…" : "派它出发" }}
              </button>
            </template>
          </template>

          <div v-if="overview && overview.records.length > 0" class="travel-records">
            <p class="travel-label">最近的旅行</p>
            <div v-for="record in overview.records.slice(0, 5)" :key="record.id" class="record">
              <span>{{ record.location?.name || "远方" }}</span>
              <span>{{ formatDate(record.depart_at) }}</span>
              <span>+{{ formatCredit(record.reward_credit) }}</span>
            </div>
          </div>
        </template>
      </section>
    </div>
  </Teleport>
</template>

<style scoped>
.travel-overlay {
  position: fixed;
  inset: 0;
  z-index: 200;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: rgba(20, 22, 26, 0.46);
  backdrop-filter: blur(12px);
}

.travel-modal {
  width: min(540px, 100%);
  max-height: min(720px, calc(100vh - 48px));
  overflow-y: auto;
  padding: 22px;
  border-radius: 24px;
  background: var(--panel);
  color: var(--text);
  box-shadow: 0 32px 80px rgba(10, 20, 40, 0.32);
}

.travel-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.travel-head h2 {
  margin: 0;
  font-size: 20px;
}

.travel-head p {
  margin: 4px 0 0;
  color: var(--muted);
  font-size: 12.5px;
}

.travel-close {
  width: 32px;
  height: 32px;
  border: 0;
  border-radius: 50%;
  background: var(--soft);
  color: var(--muted);
  font-size: 20px;
  line-height: 1;
  cursor: pointer;
}

.travel-loading {
  padding: 40px 0;
  text-align: center;
  color: var(--muted);
}

.travel-friend {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 16px;
  padding: 10px 12px;
  border-radius: 14px;
  background: var(--soft);
}

.travel-friend img {
  width: 42px;
  height: 42px;
  object-fit: contain;
}

.friend-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.friend-text strong {
  font-size: 14px;
}

.friend-text span {
  font-size: 12px;
  color: var(--muted);
}

.travel-error,
.travel-notice {
  margin-top: 12px;
  padding: 9px 12px;
  border-radius: 10px;
  font-size: 12.5px;
}

.travel-error {
  background: var(--danger-soft, #fee7e7);
  color: var(--danger, #b42318);
}

.travel-notice {
  background: rgba(31, 122, 72, 0.12);
  color: #1f7a48;
}

.travel-state {
  margin-top: 18px;
  padding: 18px;
  border-radius: 18px;
  background: var(--soft);
  text-align: center;
}

.state-title {
  margin: 0;
  font-size: 15px;
}

.state-title strong {
  color: var(--accent);
}

.travel-countdown {
  margin: 12px 0 4px;
  font-size: 34px;
  font-weight: 650;
  letter-spacing: 1px;
  font-variant-numeric: tabular-nums;
}

.state-sub {
  margin: 0;
  font-size: 12.5px;
  color: var(--muted);
}

.state-tip {
  margin: 10px 0 0;
  font-size: 12px;
  color: var(--muted);
}

.travel-letter {
  margin-top: 14px;
  padding: 16px 18px;
  border-radius: 16px;
  background: linear-gradient(160deg, rgba(255, 249, 235, 0.96), rgba(255, 244, 219, 0.9));
  border: 1px solid rgba(214, 178, 110, 0.35);
}

.letter-guide {
  margin: 0 0 8px;
  color: #8a6a2f;
  font-size: 12px;
  font-weight: 600;
}

.letter-text {
  margin: 0;
  color: #5d4a27;
  font-size: 13px;
  line-height: 1.7;
  white-space: pre-wrap;
}

.travel-label {
  margin: 20px 0 8px;
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
}

.travel-places {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.place {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px;
  border: 1px solid var(--line);
  border-radius: 14px;
  background: transparent;
  color: inherit;
  text-align: left;
  cursor: pointer;
}

.place.active {
  border-color: var(--accent);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 22%, transparent);
}

.place-photo {
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  height: 84px;
  border-radius: 10px;
  background: var(--soft);
}

.place-photo img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.place-blank {
  font-size: 24px;
}

.place-name {
  font-size: 13px;
  font-weight: 600;
}

.place-meta {
  font-size: 11px;
  color: var(--muted);
}

.travel-depart,
.travel-claim {
  width: 100%;
  margin-top: 16px;
  padding: 12px;
  border: 0;
  border-radius: 12px;
  background: var(--accent, #2f6fed);
  color: #fff;
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
}

.travel-depart:disabled,
.travel-claim:disabled {
  opacity: 0.55;
  cursor: default;
}

.travel-records {
  margin-top: 4px;
}

.record {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto auto;
  gap: 10px;
  padding: 8px 2px;
  border-top: 1px solid var(--line);
  font-size: 12px;
  color: var(--muted);
}

@media (max-width: 720px) {
  .travel-overlay {
    padding: 0;
    align-items: flex-end;
  }

  .travel-modal {
    width: 100%;
    max-height: 90vh;
    padding: 20px 18px calc(20px + env(safe-area-inset-bottom));
    border-radius: 22px 22px 0 0;
  }
}
</style>
