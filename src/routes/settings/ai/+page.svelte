<script lang="ts">
  // «今日推荐» — configuration d'un service OpenAI-compatible.
  // Rien ne quitte l'appareil tant que l'utilisateur n'a pas fourni
  // une adresse, une clé et un modèle, et activé la fonction.
  import { t } from "#lib/i18n";
  import OptionGroup from "#lib/components/ui/input/OptionGroup.svelte";
  import OptionItem from "#lib/components/ui/input/OptionItem.svelte";
  import FormInput from "#lib/components/ui/input/FormInput.svelte";
  import ToggleSwitch from "#lib/components/ui/input/ToggleSwitch.svelte";
  import GhostButton from "#lib/components/ui/button/GhostButton.svelte";
  import { settingsStore } from "#lib/stores/settings/settings.store";
  import { testLlmConnection, type ConnectionResult } from "#lib/services/ai/ai.service";

  let endpoint = $state($settingsStore.ai_endpoint);
  let apiKey = $state($settingsStore.ai_api_key);
  let model = $state($settingsStore.ai_model);
  let testing = $state(false);
  let result = $state<ConnectionResult | null>(null);

  const enabled = $derived($settingsStore.ai_enabled === "true");

  function save(key: "ai_endpoint" | "ai_api_key" | "ai_model", value: string) {
    if (value !== $settingsStore[key]) settingsStore.set(key, value);
    result = null;
  }

  async function test() {
    if (testing) return;
    testing = true;
    result = null;
    try {
      // Le store écrit de façon asynchrone : on attend la value finale avant la sonde.
      result = await testLlmConnection();
    } catch (e) {
      result = { ok: false, message: e instanceof Error ? e.message : String(e) };
    } finally {
      testing = false;
    }
  }
</script>

<OptionGroup title={$t("settings.ai")} hint={$t("settings.ai_hint")} foldKey="settings.ai">
  <OptionItem
    title={$t("settings.ai_enable")}
    desc={$t("settings.ai_enable_desc")}
    keywords="llm recommendation daily ia recommandation"
    onclick={() => settingsStore.toggle("ai_enabled")}
  >
    <ToggleSwitch
      checked={enabled}
      label={$t("settings.ai_enable")}
      onclick={() => settingsStore.toggle("ai_enabled")}
    />
  </OptionItem>

  <div class="px-5 py-4 flex flex-col gap-4 {enabled ? '' : 'opacity-45 pointer-events-none'}">
    <div class="flex flex-col gap-1.5">
      <label class="text-[13px] font-semibold text-(--rg-tx)" for="ai-endpoint">{$t("settings.ai_endpoint")}</label>
      <p class="text-[12px] text-(--rg-mu)">{$t("settings.ai_endpoint_desc")}</p>
      <FormInput
        id="ai-endpoint"
        mono
        placeholder="https://api.openai.com/v1"
        bind:value={endpoint}
        oninput={() => save("ai_endpoint", endpoint.trim())}
        onenter={test}
      />
    </div>

    <div class="flex flex-col gap-1.5">
      <label class="text-[13px] font-semibold text-(--rg-tx)" for="ai-key">{$t("settings.ai_key")}</label>
      <p class="text-[12px] text-(--rg-mu)">{$t("settings.ai_key_desc")}</p>
      <FormInput
        id="ai-key"
        mono
        password
        placeholder="sk-…"
        bind:value={apiKey}
        oninput={() => save("ai_api_key", apiKey)}
        onenter={test}
      />
    </div>

    <div class="flex flex-col gap-1.5">
      <label class="text-[13px] font-semibold text-(--rg-tx)" for="ai-model">{$t("settings.ai_model")}</label>
      <p class="text-[12px] text-(--rg-mu)">{$t("settings.ai_model_desc")}</p>
      <FormInput
        id="ai-model"
        mono
        placeholder="gpt-4o-mini"
        bind:value={model}
        oninput={() => save("ai_model", model.trim())}
        onenter={test}
      />
    </div>

    <div class="flex flex-wrap items-center gap-3">
      <GhostButton
        icon="material-symbols:network-check-rounded"
        label={testing ? $t("settings.ai_testing") : $t("settings.ai_test")}
        busy={testing}
        disabled={!endpoint || !apiKey || !model}
        onclick={test}
      />
      {#if result}
        <p class="text-[13px] {result.ok ? 'text-(--rg-gtx)' : 'text-(--rg-am)'}">
          {result.ok ? $t("settings.ai_test_ok") : $t("settings.ai_test_failed")}
          {#if !result.ok}<span class="text-(--rg-mu)">{result.message}</span>{/if}
        </p>
      {/if}
    </div>
  </div>

  <div class="mx-5 mb-4 px-4 py-3 rounded-xl border border-(--rg-line) bg-(--rg-creux)">
    <p class="text-[12px] leading-[1.5] text-(--rg-mu)">{$t("settings.ai_privacy")}</p>
  </div>
</OptionGroup>
