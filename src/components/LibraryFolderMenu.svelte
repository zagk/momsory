<script lang="ts">
  import { player } from "../lib/player.svelte";

  let menuEl: HTMLDivElement | undefined = $state();

  const menu = $derived(player.libraryFolderMenu);
  const detail = $derived(
    menu ? menu.key.replace(/^\\\\\?\\/, "") : "",
  );

  function onWindowPointerDown(event: PointerEvent) {
    if (!player.libraryFolderMenu) return;
    const target = event.target as Node | null;
    if (target && menuEl?.contains(target)) return;
    player.closeLibraryFolderMenu();
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && player.libraryFolderMenu) {
      event.preventDefault();
      player.closeLibraryFolderMenu();
    }
  }

  function deleteFolder() {
    const current = player.libraryFolderMenu;
    if (!current) return;
    player.closeLibraryFolderMenu();
    void player.promptDeleteLibraryFolder({
      key: current.key,
      title: current.title,
      count: current.count,
    });
  }
</script>

<svelte:window onpointerdown={onWindowPointerDown} onkeydown={onWindowKeydown} />

{#if menu}
  <div
    class="folder-menu"
    bind:this={menuEl}
    style={`left:${menu.x}px;top:${menu.y}px;`}
    role="dialog"
    aria-label="라이브러리 폴더 메뉴"
    tabindex="-1"
    oncontextmenu={(event) => event.preventDefault()}
  >
    <div class="fm-head">
      <div class="fm-heading">
        <span class="fm-title">폴더</span>
        <span class="fm-name" title={menu.key}>{menu.title}</span>
        <span class="fm-sub" title={detail}>{menu.count}곡</span>
      </div>
      <button
        type="button"
        class="fm-close"
        onclick={() => player.closeLibraryFolderMenu()}
        aria-label="폴더 메뉴 닫기"
        title="닫기 (Esc)"
      >✕</button>
    </div>

    <div class="fm-divider" aria-hidden="true"></div>
    <button
      type="button"
      class="fm-delete"
      onclick={deleteFolder}
      aria-label={`${menu.title} 폴더 삭제`}
      title="폴더 삭제 (삭제 시 확인·휴지통 설정을 따릅니다)"
    >
      <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6M14 10v6" />
      </svg>
      삭제
    </button>
    <div class="fm-hint">바깥 클릭/Esc 닫기</div>
  </div>
{/if}

<style>
  .folder-menu {
    position: fixed;
    z-index: 190;
    width: 228px;
    padding: 10px 11px 9px;
    border-radius: 12px;
    border: 1px solid #2c3a4b;
    background: #111821;
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
    color: #cbd7e4;
    font-size: 12px;
    text-align: left;
  }

  .fm-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 7px;
  }

  .fm-heading {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
    flex: 1;
  }

  .fm-title {
    font-size: 11px;
    font-weight: 700;
    color: #ffd08a;
    letter-spacing: 0.02em;
  }

  .fm-name {
    font-size: 12px;
    font-weight: 600;
    color: #dbe7f5;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .fm-sub {
    font-family: var(--mono);
    font-size: 9.5px;
    color: #7f90a4;
  }

  .fm-close {
    flex: none;
    width: 20px;
    height: 20px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #6d7d90;
    font-size: 9px;
  }

  .fm-close:hover {
    color: #fff;
    background: #1c2734;
  }

  .fm-divider {
    height: 1px;
    margin: 7px 0;
    background: #1b2632;
  }

  .fm-delete {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    width: 100%;
    height: 28px;
    border-radius: 7px;
    background: rgba(255, 112, 112, 0.1);
    border: 1px solid rgba(255, 112, 112, 0.28);
    color: #ff9b9b;
    font-size: 11px;
    font-weight: 700;
    transition: background 0.12s, border-color 0.12s, color 0.12s;
  }

  .fm-delete:hover {
    background: rgba(255, 112, 112, 0.2);
    border-color: rgba(255, 112, 112, 0.5);
    color: #ffb8b8;
  }

  .fm-hint {
    margin-top: 6px;
    text-align: center;
    font-size: 9.5px;
    line-height: 1.4;
    color: #66788c;
  }
</style>
