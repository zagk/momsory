<script lang="ts">
  import { player } from "../lib/player.svelte";

  /** Dark, text-friendly row backgrounds; any #rrggbb can be picked below. */
  const PRESET_COLORS: { name: string; value: string }[] = [
    { name: "빨강", value: "#7a2b3a" },
    { name: "주황", value: "#7a4e1e" },
    { name: "노랑", value: "#6b6420" },
    { name: "초록", value: "#245f43" },
    { name: "청록", value: "#1f5866" },
    { name: "파랑", value: "#274c8a" },
    { name: "보라", value: "#523a86" },
    { name: "분홍", value: "#7a3563" },
  ];

  let menuEl: HTMLDivElement | undefined = $state();

  function applyColor(trackId: string, color: string | null) {
    void player.setTrackColor(trackId, color);
    player.closeTrackMenu();
  }

  function revealFolder() {
    const track = player.trackMenu?.track;
    if (!track) return;
    player.closeTrackMenu();
    void player.revealInExplorer(track);
  }

  const coverLabel = $derived(player.coverFinderMenuLabel);

  function findCover() {
    const track = player.trackMenu?.track;
    if (!track) return;
    player.closeTrackMenu();
    void player.findCoverForTrack(track);
  }

  function onWindowPointerDown(event: PointerEvent) {
    if (!player.trackMenu) return;
    const target = event.target as Node | null;
    if (target && menuEl?.contains(target)) return;
    player.closeTrackMenu();
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && player.trackMenu) {
      event.preventDefault();
      player.closeTrackMenu();
    }
  }

  function deleteTrack() {
    const menu = player.trackMenu;
    if (!menu) return;
    player.closeTrackMenu();
    if (menu.source === "library") void player.promptDeleteLibraryTrack(menu.track);
    else void player.promptDeleteTrack(menu.track, menu.index);
  }
</script>

<svelte:window onpointerdown={onWindowPointerDown} onkeydown={onWindowKeydown} />

{#if player.trackMenu}
  {@const menu = player.trackMenu}
  {@const current = player.state.trackColors[menu.track.id] ?? null}
  <div
    class="track-menu"
    bind:this={menuEl}
    style={`left:${menu.x}px;top:${menu.y}px;`}
    role="dialog"
    aria-label="곡 배경색 변경"
    tabindex="-1"
    oncontextmenu={(event) => event.preventDefault()}
  >
    <div class="tm-head">
      <div class="tm-heading">
        <span class="tm-title">색 변경</span>
        <span class="tm-track" title={menu.track.relativePath}>{menu.track.title}</span>
      </div>
      <button
        type="button"
        class="tm-close"
        onclick={() => player.closeTrackMenu()}
        aria-label="색 변경 닫기"
        title="닫기 (Esc)"
      >✕</button>
    </div>

    <div class="tm-swatches" role="group" aria-label="배경색 선택">
      <button
        type="button"
        class="tm-swatch tm-none"
        class:selected={current === null}
        onclick={() => applyColor(menu.track.id, null)}
        aria-label="기본 배경색"
        aria-pressed={current === null}
        title="기본 배경색"
      ><span></span></button>
      {#each PRESET_COLORS as preset (preset.value)}
        <button
          type="button"
          class="tm-swatch"
          class:selected={current === preset.value}
          style={`--sw:${preset.value};`}
          onclick={() => applyColor(menu.track.id, preset.value)}
          aria-label={`${preset.name} 배경색`}
          aria-pressed={current === preset.value}
          title={preset.name}
        ></button>
      {/each}
    </div>

    <label class="tm-custom">
      <span class="tm-custom-label">직접 선택</span>
      <input
        type="color"
        value={current ?? "#3b5998"}
        oninput={(event) => void player.setTrackColor(menu.track.id, (event.currentTarget as HTMLInputElement).value)}
        aria-label="직접 배경색 선택"
        title="원하는 배경색 직접 선택"
      />
      <span class="tm-code">{current ?? "기본"}</span>
    </label>

    <div class="tm-divider" aria-hidden="true"></div>
    <button
      type="button"
      class="tm-reveal"
      onclick={revealFolder}
      aria-label="해당 폴더로 가기"
      title="탐색기에서 이 곡이 들어 있는 폴더를 열고 파일을 선택합니다"
    >
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
        <path d="M9 13h6M12.5 10.5 15 13l-2.5 2.5" />
      </svg>
      해당 폴더로 가기
    </button>

    {#if coverLabel}
      <button
        type="button"
        class="tm-reveal"
        onclick={findCover}
        aria-label={coverLabel}
        title="플러그인으로 앨범 커버를 검색해 이 곡 폴더에 cover.jpg/png로 저장합니다"
      >
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="m16.5 16.5 4.5 4.5M8 11h6M11 8v6" />
        </svg>
        {coverLabel}
      </button>
    {/if}

    <div class="tm-divider" aria-hidden="true"></div>
    <button
      type="button"
      class="tm-delete"
      onclick={deleteTrack}
      aria-label="곡 삭제"
      title="곡 삭제 (삭제 시 확인·휴지통 설정을 따릅니다)"
    >
      <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6M14 10v6" />
      </svg>
      삭제
    </button>

    <div class="tm-hint">바깥 클릭/Esc 닫기</div>
  </div>
{/if}

<style>
  .track-menu {
    position: fixed;
    z-index: 190;
    width: 236px;
    padding: 10px 11px 9px;
    border-radius: 12px;
    border: 1px solid #2c3a4b;
    background: #111821;
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
    color: #cbd7e4;
    font-size: 12px;
    text-align: left;
  }

  .tm-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 8px;
  }

  .tm-heading {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .tm-title {
    font-size: 11.5px;
    font-weight: 700;
    color: #ffd08a;
    letter-spacing: 0.02em;
  }

  .tm-track {
    font-size: 10.5px;
    color: #8496aa;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .tm-close {
    flex: none;
    width: 20px;
    height: 20px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #6d7d90;
    font-size: 9px;
  }

  .tm-close:hover {
    color: #fff;
    background: #1c2734;
  }

  .tm-swatches {
    display: grid;
    grid-template-columns: repeat(9, 1fr);
    gap: 5px;
    margin-bottom: 9px;
  }

  .tm-swatch {
    position: relative;
    width: 100%;
    aspect-ratio: 1 / 1;
    border-radius: 6px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    background: var(--sw, #2a3440);
    transition: transform 0.1s, box-shadow 0.1s, border-color 0.1s;
  }

  .tm-swatch:hover {
    transform: scale(1.1);
    border-color: rgba(255, 255, 255, 0.45);
  }

  .tm-swatch.selected {
    border-color: #ffd08a;
    box-shadow: 0 0 0 2px rgba(255, 164, 43, 0.45);
  }

  .tm-none {
    background: #141c26;
    overflow: hidden;
  }

  .tm-none span {
    position: absolute;
    left: -2px;
    right: -2px;
    top: 50%;
    height: 2px;
    background: #ff6b6b;
    transform: rotate(-45deg);
  }

  .tm-custom {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 6px 7px;
    border-radius: 8px;
    background: #0b1118;
    border: 1px solid #1c2733;
    cursor: pointer;
  }

  .tm-custom-label {
    font-size: 11px;
    color: #a9b8ca;
    font-weight: 600;
  }

  .tm-custom input[type="color"] {
    width: 26px;
    height: 21px;
    padding: 0;
    border: 1px solid #2a3747;
    border-radius: 5px;
    background: #0b1016;
    cursor: pointer;
  }

  .tm-custom input[type="color"]::-webkit-color-swatch-wrapper {
    padding: 2px;
  }

  .tm-custom input[type="color"]::-webkit-color-swatch {
    border: none;
    border-radius: 3px;
  }

  .tm-code {
    margin-left: auto;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #7f90a4;
  }

  .tm-divider {
    height: 1px;
    margin: 8px 0 7px;
    background: #1b2632;
  }

  .tm-reveal {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    width: 100%;
    height: 28px;
    border-radius: 7px;
    background: rgba(255, 255, 255, 0.045);
    border: 1px solid #263444;
    color: #b9c8d9;
    font-size: 11px;
    font-weight: 600;
    transition: background 0.12s, border-color 0.12s, color 0.12s;
  }

  .tm-reveal + .tm-reveal {
    margin-top: 6px;
  }

  .tm-reveal:hover {
    background: rgba(255, 164, 43, 0.1);
    border-color: rgba(255, 164, 43, 0.4);
    color: #ffd08a;
  }

  .tm-delete {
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

  .tm-delete:hover {
    background: rgba(255, 112, 112, 0.2);
    border-color: rgba(255, 112, 112, 0.5);
    color: #ffb8b8;
  }

  .tm-hint {
    margin-top: 6px;
    text-align: center;
    font-size: 9.5px;
    line-height: 1.4;
    color: #66788c;
  }
</style>
