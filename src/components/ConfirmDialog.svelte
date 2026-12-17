<script lang="ts">
  import { player } from "../lib/player.svelte";

  let confirmBtn: HTMLButtonElement | undefined = $state();

  $effect(() => {
    if (player.confirmDialog) confirmBtn?.focus();
  });

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && player.confirmDialog) {
      event.preventDefault();
      event.stopPropagation();
      player.resolveConfirm(false);
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if player.confirmDialog}
  {@const dialog = player.confirmDialog}
  <div class="confirm-overlay">
    <div
      class="confirm-backdrop"
      role="presentation"
      onclick={() => player.resolveConfirm(false)}
    ></div>
    <div
      class="confirm-card"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="confirm-title"
      aria-describedby="confirm-message"
    >
      <div class="confirm-head">
        <span class="confirm-icon" class:danger={dialog.tone === "danger"} aria-hidden="true">
          {#if dialog.tone === "danger"}
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6M14 10v6" />
            </svg>
          {:else}
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="9" />
              <path d="M12 8v5M12 16h.01" />
            </svg>
          {/if}
        </span>
        <h2 id="confirm-title">{dialog.title}</h2>
      </div>
      <p id="confirm-message" class="confirm-message">{dialog.message}</p>
      {#if dialog.detail}
        <div class="confirm-detail">{dialog.detail}</div>
      {/if}
      {#if dialog.tone === "danger"}
        <div class="confirm-note">Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다.</div>
      {/if}
      <div class="confirm-actions">
        <button
          type="button"
          class="confirm-btn cancel"
          onclick={() => player.resolveConfirm(false)}
        >{dialog.cancelLabel}</button>
        <button
          type="button"
          class="confirm-btn primary"
          class:danger={dialog.tone === "danger"}
          bind:this={confirmBtn}
          onclick={() => player.resolveConfirm(true)}
        >{dialog.confirmLabel}</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .confirm-overlay {
    position: fixed;
    inset: 0;
    z-index: 240;
    display: grid;
    place-items: center;
    padding: 20px;
  }

  .confirm-backdrop {
    position: absolute;
    inset: 0;
    background: rgba(5, 8, 12, 0.66);
    backdrop-filter: blur(3px);
  }

  .confirm-card {
    position: relative;
    width: min(380px, 100%);
    padding: 16px 16px 14px;
    border-radius: 14px;
    background: #111821;
    border: 1px solid #2a3747;
    box-shadow: 0 22px 56px rgba(0, 0, 0, 0.6);
    color: #d7e2ee;
  }

  .confirm-head {
    display: flex;
    align-items: center;
    gap: 9px;
    margin-bottom: 8px;
  }

  .confirm-icon {
    flex: none;
    width: 30px;
    height: 30px;
    display: grid;
    place-items: center;
    border-radius: 9px;
    background: rgba(255, 164, 43, 0.14);
    border: 1px solid rgba(255, 164, 43, 0.32);
    color: #ffbe5c;
  }

  .confirm-icon.danger {
    background: rgba(255, 112, 112, 0.13);
    border-color: rgba(255, 112, 112, 0.32);
    color: #ff9b9b;
  }

  .confirm-card h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
    color: #f2f6fb;
  }

  .confirm-message {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.55;
    color: #b9c6d6;
    overflow-wrap: anywhere;
  }

  .confirm-detail {
    margin-top: 8px;
    padding: 7px 8px;
    border-radius: 7px;
    background: #0b1118;
    border: 1px solid #1b2632;
    font-family: var(--mono);
    font-size: 10px;
    line-height: 1.5;
    color: #8698ad;
    overflow-wrap: anywhere;
    user-select: text;
  }

  .confirm-note {
    margin-top: 8px;
    font-size: 10.5px;
    line-height: 1.45;
    color: #7f90a4;
  }

  .confirm-actions {
    display: flex;
    justify-content: flex-end;
    gap: 7px;
    margin-top: 14px;
  }

  .confirm-btn {
    height: 32px;
    padding: 0 13px;
    border-radius: 8px;
    font-size: 12px;
    font-weight: 700;
    white-space: nowrap;
    transition: filter 0.12s, background 0.12s, border-color 0.12s, color 0.12s;
  }

  .confirm-btn.cancel {
    background: #131c26;
    border: 1px solid #243140;
    color: #c6d2e0;
  }

  .confirm-btn.cancel:hover {
    background: #1a2632;
    color: #fff;
  }

  .confirm-btn.primary {
    background: linear-gradient(135deg, #ffb43a, #ff8a1c);
    border: 1px solid rgba(255, 164, 43, 0.6);
    color: #1a1208;
  }

  .confirm-btn.primary.danger {
    background: linear-gradient(135deg, #ff8f6b, #ff5d5d);
    border-color: rgba(255, 112, 112, 0.6);
    color: #22090b;
  }

  .confirm-btn.primary:hover {
    filter: brightness(1.08);
  }

  .confirm-btn:focus-visible {
    outline: 2px solid rgba(255, 164, 43, 0.65);
    outline-offset: 2px;
  }
</style>
