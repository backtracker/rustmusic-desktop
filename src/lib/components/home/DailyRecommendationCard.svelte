<script lang="ts">
  // Carte «今日推荐» : une vraie playlist générée par le LLM, ou un mix local
  // explicitement étiqueté quand la fonction est désactivée / indisponible.
  import { get } from "svelte/store";
  import Icon from "@iconify/svelte";
  import { t } from "#lib/i18n";
  import MixCard from "#lib/components/mix/MixCard.svelte";
  import { settingsStore } from "#lib/stores/settings/settings.store";
  import { profilSelector } from "#lib/stores/profil/profil.store";
  import {
    getDailyRecommendation,
    renewDailyRecommendation,
    type DailyRecommendation,
  } from "#lib/services/ai/ai.service";

  let { libraryId }: { libraryId: number } = $props();

  let rec = $state<DailyRecommendation | null>(null);
  let started = $state(false);
  let loading = $state(true);
  let renewing = $state(false);

  const enabled = $derived($settingsStore.ai_enabled === "true");

  function profileId(): number | null {
    return get(profilSelector).profilSelected?.id ?? null;
  }

  async function load(renew = false) {
    const pid = profileId();
    if (pid == null) return;
    try {
      rec = renew
        ? await renewDailyRecommendation(pid, libraryId)
        : await getDailyRecommendation(pid, libraryId);
    } catch (e) {
      console.warn("[daily] card unavailable:", e);
      rec = null;
    } finally {
      loading = false;
      renewing = false;
    }
  }

  // La fonction reste invisible si l'utilisateur ne l'a pas activée dans les réglages.
  $effect(() => {
    if (!enabled) {
      rec = null;
      started = false;
      loading = false;
      return;
    }
    if (!started) {
      started = true;
      void load();
    }
  });

  async function renewSet() {
    if (renewing) return;
    renewing = true;
    await load(true);
  }
</script>

{#if enabled && (rec || loading)}
  <section class="flex flex-col gap-4">
    <div class="flex items-baseline justify-between gap-4">
      <h2 class="text-2xl font-bold tracking-tight text-neutral-900 dark:text-neutral-100">
        {$t("home.daily_recommend")}
      </h2>
      {#if rec && rec.source === "llm"}
        <button
          type="button"
          onclick={renewSet}
          disabled={renewing}
          class="flex items-center gap-1.5 text-sm font-semibold text-emerald-600 dark:text-emerald-400
                 hover:text-emerald-500 dark:hover:text-emerald-300 cursor-pointer transition-colors disabled:opacity-50"
        >
          <Icon icon="lucide:refresh-cw" width={14} /> {$t("home.daily_renew")}
        </button>
      {/if}
    </div>

    <div class="grid grid-cols-1 @xl:grid-cols-2 @4xl:grid-cols-4 gap-4 @4xl:gap-5">
      {#if rec}
        <MixCard
          {libraryId}
          cle="daily-{rec.playlist_id}"
          source={{ playlistId: rec.playlist_id }}
          type={rec.source === "llm" ? $t("home.daily_recommend") : $t("home.daily_recommend_fallback")}
          nom="今日推荐"
          aide={rec.reason}
          h={4}
          variante="horizontale"
        />
      {:else}
        <div class="h-32 animate-pulse rounded-2xl bg-neutral-200/60 dark:bg-white/6"></div>
      {/if}
    </div>
  </section>
{/if}
