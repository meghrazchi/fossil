<script lang="ts">
  import {
    ExternalLink,
    Trash2,
    File,
    Folder,
    Sparkles,
    Layers,
    FileCode2,
    Clock,
    BarChart3,
    Copy,
    HardDrive,
    History,
    Camera,
    ShieldCheck,
    Activity,
  } from '@lucide/svelte';
  import { CATEGORY_BY_KEY } from '../lib/colors';
  import { formatBytes, formatCount, formatDate, formatPercent } from '../lib/format';
  import type {
    CleanupPlan,
    DevCachesReport,
    DuplicateReport,
    FileCategory,
    GroupEntry,
    NodeItem,
    SizeMetric,
    SnapshotDiff,
    SnapshotSummary,
    StorageAnalytics,
  } from '../lib/types';

  export type InspectorTab =
    | 'largest'
    | 'category'
    | 'extension'
    | 'bloat'
    | 'tiers'
    | 'duplicates'
    | 'caches'
    | 'snapshots'
    | 'plan'
    | 'analytics';

  interface Props {
    activeTab: InspectorTab;
    metric: SizeMetric;
    largestFiles: NodeItem[];
    largestTotal: number;
    categoryGroups: GroupEntry[];
    extensionGroups: GroupEntry[];
    sizeTierGroups: GroupEntry[];
    ageGroups: GroupEntry[];
    bloatDirs: NodeItem[];
    duplicateReport: DuplicateReport | null;
    duplicatesLoading: boolean;
    devCachesReport: DevCachesReport | null;
    devCachesLoading: boolean;
    snapshots: SnapshotSummary[];
    snapshotDiff: SnapshotDiff | null;
    snapshotsLoading: boolean;
    cleanupPlan: CleanupPlan | null;
    cleanupPlanLoading: boolean;
    storageAnalytics: StorageAnalytics | null;
    analyticsLoading: boolean;
    activeExtFilter: string | null;
    onTabChange: (tab: InspectorTab) => void;
    onSaveSnapshot: () => void;
    onDiffSnapshot: (id: string) => void;
    onBatchTrash: (nodeIds: number[]) => void;
    onSearchExtension: (ext: string) => void;
    onSelectCategory: (cat: FileCategory | null) => void;
    onSelectExtension: (ext: string | null) => void;
    onZoom: (nodeId: number) => void;
    onReveal: (nodeId: number) => void;
    onTrash: (nodeId: number) => void;
    onContextMenu: (nodeId: number, x: number, y: number) => void;
  }

  let {
    activeTab,
    metric,
    largestFiles,
    largestTotal,
    categoryGroups,
    extensionGroups,
    sizeTierGroups,
    ageGroups,
    bloatDirs,
    duplicateReport,
    duplicatesLoading,
    devCachesReport,
    devCachesLoading,
    snapshots,
    snapshotDiff,
    snapshotsLoading,
    cleanupPlan,
    cleanupPlanLoading,
    storageAnalytics,
    analyticsLoading,
    activeExtFilter,
    onTabChange,
    onSaveSnapshot,
    onDiffSnapshot,
    onBatchTrash,
    onSearchExtension,
    onSelectCategory,
    onSelectExtension,
    onZoom,
    onReveal,
    onTrash,
    onContextMenu,
  }: Props = $props();

  function nodeSize(n: NodeItem): number {
    return metric === 'disk' ? n.disk_size : n.logical_size;
  }

  function groupSize(g: GroupEntry): number {
    return metric === 'disk' ? g.disk_size : g.logical_size;
  }

  let selectedPlanIds = $state<number[]>([]);

  function togglePlanId(id: number) {
    if (selectedPlanIds.includes(id)) {
      selectedPlanIds = selectedPlanIds.filter((x) => x !== id);
    } else {
      selectedPlanIds = [...selectedPlanIds, id];
    }
  }

  function selectAllSafe() {
    if (!cleanupPlan) return;
    selectedPlanIds = cleanupPlan.items.filter((i) => i.tier === 'safe').map((i) => i.id);
  }

  let selectedPlanBytes = $derived.by(() => {
    if (!cleanupPlan || selectedPlanIds.length === 0) return 0;
    const set = new Set(selectedPlanIds);
    return cleanupPlan.items
      .filter((i) => set.has(i.id))
      .reduce((acc, i) => acc + i.reclaimable_bytes, 0);
  });
</script>

<div class="flex h-full flex-col border-t border-zinc-800/90 bg-zinc-950">
  <!-- Tabs Bar -->
  <div class="flex items-center justify-between border-b border-zinc-800/80 px-2.5 py-1.5">
    <div class="flex items-center gap-1">
      <button
        onclick={() => onTabChange('largest')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'largest'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <BarChart3 class="h-3.5 w-3.5 text-cyan-400" />
        Largest Files
        <span class="rounded bg-zinc-900/90 px-1.5 py-0.2 text-[10px] tabular-nums text-zinc-400">
          {formatCount(largestTotal)}
        </span>
      </button>

      <button
        onclick={() => onTabChange('category')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'category'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <Layers class="h-3.5 w-3.5 text-purple-400" />
        By Category
      </button>

      <button
        onclick={() => onTabChange('extension')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'extension'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <FileCode2 class="h-3.5 w-3.5 text-amber-400" />
        By Extension
      </button>

      <button
        onclick={() => onTabChange('bloat')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'bloat'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <Sparkles class="h-3.5 w-3.5 text-emerald-400" />
        Heavy Bloat Dirs
        {#if bloatDirs.length > 0}
          <span class="rounded bg-cyan-500/15 px-1.5 py-0.2 text-[10px] tabular-nums text-cyan-300">
            {bloatDirs.length}
          </span>
        {/if}
      </button>

      <button
        onclick={() => onTabChange('tiers')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'tiers'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <Clock class="h-3.5 w-3.5 text-rose-400" />
        Size &amp; Age Groups
      </button>

      <button
        onclick={() => onTabChange('duplicates')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'duplicates'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <Copy class="h-3.5 w-3.5 text-orange-400" />
        Duplicates
        {#if duplicateReport && duplicateReport.total_groups > 0}
          <span
            class="rounded bg-orange-500/15 px-1.5 py-0.2 text-[10px] tabular-nums text-orange-300"
          >
            {duplicateReport.total_groups}
          </span>
        {/if}
      </button>

      <button
        onclick={() => onTabChange('caches')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'caches'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <HardDrive class="h-3.5 w-3.5 text-indigo-400" />
        Dev &amp; AI Caches
      </button>

      <button
        onclick={() => onTabChange('snapshots')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'snapshots'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <History class="h-3.5 w-3.5 text-teal-400" />
        Snapshots
      </button>

      <button
        onclick={() => onTabChange('plan')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'plan'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <ShieldCheck class="h-3.5 w-3.5 text-emerald-400" />
        Cleanup Plan
        {#if cleanupPlan && cleanupPlan.total_items > 0}
          <span
            class="rounded bg-emerald-500/15 px-1.5 py-0.2 text-[10px] tabular-nums text-emerald-300"
          >
            {cleanupPlan.total_items}
          </span>
        {/if}
      </button>

      <button
        onclick={() => onTabChange('analytics')}
        class="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition {activeTab ===
        'analytics'
          ? 'bg-zinc-800 text-white'
          : 'text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200'}"
      >
        <Activity class="h-3.5 w-3.5 text-sky-400" />
        Analytics
      </button>
    </div>

    {#if activeExtFilter}
      <button
        onclick={() => onSelectExtension(null)}
        class="cursor-pointer rounded border border-amber-500/40 bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-200 hover:bg-amber-500/25"
      >
        Extension: .{activeExtFilter} &times;
      </button>
    {/if}
  </div>

  <!-- Tab Body -->
  <div class="flex-1 overflow-auto">
    {#if activeTab === 'largest'}
      <table class="w-full border-collapse text-left text-xs">
        <thead class="sticky top-0 z-10 bg-zinc-900/95 text-[11px] text-zinc-400 backdrop-blur">
          <tr>
            <th class="px-3 py-1.5 font-medium">File</th>
            <th class="px-3 py-1.5 font-medium">Category</th>
            <th class="px-3 py-1.5 text-right font-medium">Disk Usage</th>
            <th class="px-3 py-1.5 text-right font-medium">Logical</th>
            <th class="px-3 py-1.5 text-right font-medium">Modified</th>
            <th class="px-3 py-1.5 text-right font-medium">Actions</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-zinc-900">
          {#each largestFiles as f (f.id)}
            {@const cat = CATEGORY_BY_KEY[f.category] ?? CATEGORY_BY_KEY.other}
            <tr
              oncontextmenu={(e) => {
                e.preventDefault();
                onContextMenu(f.id, e.clientX, e.clientY);
              }}
              class="group hover:bg-zinc-900/80"
            >
              <td class="max-w-[340px] px-3 py-1.5">
                <div class="flex items-center gap-2">
                  <File class="h-3.5 w-3.5 shrink-0" style="color: {cat.color};" />
                  <div class="min-w-0">
                    <div class="truncate font-medium text-zinc-100">{f.name}</div>
                    <div class="truncate text-[10px] text-zinc-500" title={f.path}>{f.path}</div>
                  </div>
                </div>
              </td>
              <td class="px-3 py-1.5">
                <span class="rounded border px-1.5 py-0.5 text-[10px] font-medium {cat.badgeClass}">
                  {cat.label}
                </span>
              </td>
              <td class="px-3 py-1.5 text-right font-semibold text-zinc-100 tabular-nums">
                {formatBytes(f.disk_size)}
              </td>
              <td class="px-3 py-1.5 text-right text-zinc-400 tabular-nums">
                {formatBytes(f.logical_size)}
              </td>
              <td class="px-3 py-1.5 text-right text-zinc-400 tabular-nums">
                {formatDate(f.modified_ts)}
              </td>
              <td class="px-3 py-1.5 text-right">
                <div class="inline-flex items-center gap-1">
                  <button
                    title="Reveal in File Manager"
                    onclick={() => onReveal(f.id)}
                    class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
                  >
                    <ExternalLink class="h-3.5 w-3.5" />
                  </button>
                  <button
                    title="Move to Trash"
                    onclick={() => onTrash(f.id)}
                    class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-rose-500/20 hover:text-rose-300"
                  >
                    <Trash2 class="h-3.5 w-3.5" />
                  </button>
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else if activeTab === 'category'}
      <table class="w-full border-collapse text-left text-xs">
        <thead class="sticky top-0 z-10 bg-zinc-900/95 text-[11px] text-zinc-400">
          <tr>
            <th class="px-3 py-1.5 font-medium">Category</th>
            <th class="px-3 py-1.5 font-medium">Share</th>
            <th class="px-3 py-1.5 text-right font-medium">Files</th>
            <th class="px-3 py-1.5 text-right font-medium">Disk Usage</th>
            <th class="px-3 py-1.5 text-right font-medium">Logical</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-zinc-900">
          {#each categoryGroups as g (g.key)}
            {@const meta = g.category ? CATEGORY_BY_KEY[g.category] : CATEGORY_BY_KEY.other}
            <tr
              onclick={() => {
                if (g.category) {
                  onSelectCategory(g.category);
                  onTabChange('largest');
                }
              }}
              class="cursor-pointer hover:bg-zinc-900/80"
            >
              <td class="px-3 py-2 font-medium text-zinc-100">
                <div class="flex items-center gap-2">
                  <span class="h-2.5 w-2.5 rounded-full" style="background-color: {meta.color};"
                  ></span>
                  {g.label}
                </div>
              </td>
              <td class="w-56 px-3 py-2">
                <div class="flex items-center gap-2">
                  <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-zinc-800">
                    <div
                      class="h-full rounded-full"
                      style="width: {Math.min(100, g.percent)}%; background-color: {meta.color};"
                    ></div>
                  </div>
                  <span class="w-11 text-right text-[11px] tabular-nums text-zinc-400">
                    {formatPercent(g.percent)}
                  </span>
                </div>
              </td>
              <td class="px-3 py-2 text-right tabular-nums text-zinc-300">
                {formatCount(g.file_count)}
              </td>
              <td class="px-3 py-2 text-right font-semibold tabular-nums text-zinc-100">
                {formatBytes(g.disk_size)}
              </td>
              <td class="px-3 py-2 text-right tabular-nums text-zinc-400">
                {formatBytes(g.logical_size)}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else if activeTab === 'extension'}
      <table class="w-full border-collapse text-left text-xs">
        <thead class="sticky top-0 z-10 bg-zinc-900/95 text-[11px] text-zinc-400">
          <tr>
            <th class="px-3 py-1.5 font-medium">Extension</th>
            <th class="px-3 py-1.5 font-medium">Category</th>
            <th class="px-3 py-1.5 font-medium">Share</th>
            <th class="px-3 py-1.5 text-right font-medium">Files</th>
            <th class="px-3 py-1.5 text-right font-medium">Size</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-zinc-900">
          {#each extensionGroups as g (g.key)}
            {@const meta = g.category ? CATEGORY_BY_KEY[g.category] : CATEGORY_BY_KEY.other}
            <tr
              onclick={() => {
                if (g.key) {
                  onSelectExtension(g.key);
                  onTabChange('largest');
                }
              }}
              class="cursor-pointer hover:bg-zinc-900/80"
            >
              <td class="px-3 py-1.5 font-mono font-semibold text-zinc-100">{g.label}</td>
              <td class="px-3 py-1.5">
                <span class="rounded border px-1.5 py-0.5 text-[10px] {meta.badgeClass}">
                  {meta.label}
                </span>
              </td>
              <td class="w-48 px-3 py-1.5">
                <div class="flex items-center gap-2">
                  <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-zinc-800">
                    <div
                      class="h-full rounded-full"
                      style="width: {Math.min(100, g.percent)}%; background-color: {meta.color};"
                    ></div>
                  </div>
                  <span class="w-11 text-right text-[11px] tabular-nums text-zinc-400">
                    {formatPercent(g.percent)}
                  </span>
                </div>
              </td>
              <td class="px-3 py-1.5 text-right tabular-nums text-zinc-300">
                {formatCount(g.file_count)}
              </td>
              <td class="px-3 py-1.5 text-right font-semibold tabular-nums text-zinc-100">
                {formatBytes(groupSize(g))}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else if activeTab === 'bloat'}
      {#if bloatDirs.length === 0}
        <div class="p-8 text-center text-xs text-zinc-500">
          No regeneratable build or cache directories detected in this folder.
        </div>
      {:else}
        <table class="w-full border-collapse text-left text-xs">
          <thead class="sticky top-0 z-10 bg-zinc-900/95 text-[11px] text-zinc-400">
            <tr>
              <th class="px-3 py-1.5 font-medium">Directory</th>
              <th class="px-3 py-1.5 font-medium">What Is It</th>
              <th class="px-3 py-1.5 text-right font-medium">Files</th>
              <th class="px-3 py-1.5 text-right font-medium">Reclaimable</th>
              <th class="px-3 py-1.5 text-right font-medium">Actions</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-zinc-900">
            {#each bloatDirs as dir (dir.id)}
              <tr class="hover:bg-zinc-900/80">
                <td class="max-w-[300px] px-3 py-1.5">
                  <button
                    onclick={() => onZoom(dir.id)}
                    class="flex cursor-pointer items-center gap-2 text-left"
                  >
                    <Folder class="h-3.5 w-3.5 shrink-0 text-cyan-400" />
                    <div class="min-w-0">
                      <div class="truncate font-medium text-zinc-100 hover:text-cyan-300">
                        {dir.name}
                      </div>
                      <div class="truncate text-[10px] text-zinc-500" title={dir.path}>
                        {dir.path}
                      </div>
                    </div>
                  </button>
                </td>
                <td class="px-3 py-1.5 text-[11px] text-cyan-300/90">
                  {dir.bloat_reason ?? 'Build/Cache artifact'}
                </td>
                <td class="px-3 py-1.5 text-right tabular-nums text-zinc-400">
                  {formatCount(dir.file_count)}
                </td>
                <td class="px-3 py-1.5 text-right font-semibold tabular-nums text-zinc-100">
                  {formatBytes(nodeSize(dir))}
                </td>
                <td class="px-3 py-1.5 text-right">
                  <div class="inline-flex items-center gap-1">
                    <button
                      title="Reveal in File Manager"
                      onclick={() => onReveal(dir.id)}
                      class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
                    >
                      <ExternalLink class="h-3.5 w-3.5" />
                    </button>
                    <button
                      title="Move to Trash"
                      onclick={() => onTrash(dir.id)}
                      class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-rose-500/20 hover:text-rose-300"
                    >
                      <Trash2 class="h-3.5 w-3.5" />
                    </button>
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    {:else if activeTab === 'tiers'}
      <div class="grid grid-cols-1 gap-4 p-3 md:grid-cols-2">
        <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-3">
          <h3 class="mb-2 text-[11px] font-semibold tracking-wider text-zinc-400 uppercase">
            Grouped by File Size Tier
          </h3>
          <div class="space-y-2">
            {#each sizeTierGroups as g (g.key)}
              <div class="space-y-1 text-xs">
                <div class="flex items-center justify-between">
                  <span class="font-medium text-zinc-200">{g.label}</span>
                  <span class="tabular-nums text-zinc-300">
                    {formatBytes(groupSize(g))}
                    <span class="text-zinc-500">({formatCount(g.file_count)} files)</span>
                  </span>
                </div>
                <div class="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
                  <div
                    class="h-full rounded-full bg-cyan-500"
                    style="width: {Math.min(100, g.percent)}%"
                  ></div>
                </div>
              </div>
            {/each}
          </div>
        </div>

        <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-3">
          <h3 class="mb-2 text-[11px] font-semibold tracking-wider text-zinc-400 uppercase">
            Grouped by File Age (Last Modified)
          </h3>
          <div class="space-y-2">
            {#each ageGroups as g (g.key)}
              <div class="space-y-1 text-xs">
                <div class="flex items-center justify-between">
                  <span class="font-medium text-zinc-200">{g.label}</span>
                  <span class="tabular-nums text-zinc-300">
                    {formatBytes(groupSize(g))}
                    <span class="text-zinc-500">({formatCount(g.file_count)} files)</span>
                  </span>
                </div>
                <div class="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
                  <div
                    class="h-full rounded-full bg-amber-500"
                    style="width: {Math.min(100, g.percent)}%"
                  ></div>
                </div>
              </div>
            {/each}
          </div>
        </div>
      </div>
    {:else if activeTab === 'duplicates'}
      <div class="p-3 space-y-3 text-xs">
        {#if duplicatesLoading}
          <div class="py-8 text-center text-zinc-400">
            Scanning for duplicate files with parallel BLAKE3 hashing...
          </div>
        {:else if !duplicateReport || duplicateReport.groups.length === 0}
          <div class="py-8 text-center text-zinc-500">
            No duplicate files (&ge; 1 MB) detected in this folder.
          </div>
        {:else}
          <div class="flex items-center justify-between text-zinc-400">
            <span>
              Found <strong class="text-zinc-200">{duplicateReport.total_groups}</strong> duplicate
              group(s) ({duplicateReport.total_duplicate_files} files)
            </span>
            <span class="font-medium text-orange-300 tabular-nums">
              Wasted: {formatBytes(duplicateReport.total_wasted_bytes)}
            </span>
          </div>

          <div class="space-y-2">
            {#each duplicateReport.groups as group (group.hash)}
              <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 p-2.5 space-y-1.5">
                <div class="flex items-center justify-between text-[11px]">
                  <span class="font-mono text-zinc-400">
                    {formatBytes(group.size_bytes)} &times; {group.files.length} copies
                  </span>
                  <span class="text-orange-300 tabular-nums">
                    Reclaimable: {formatBytes(group.wasted_bytes)}
                  </span>
                </div>
                <div class="space-y-1">
                  {#each group.files as file, idx (file.id)}
                    <div
                      class="flex items-center justify-between gap-2 rounded px-2 py-1 hover:bg-zinc-800/70"
                    >
                      <div class="flex items-center gap-2 min-w-0">
                        <File class="h-3.5 w-3.5 shrink-0 text-zinc-400" />
                        <span
                          class="truncate font-mono text-[11px] text-zinc-200"
                          title={file.path}
                        >
                          {file.path}
                        </span>
                        {#if idx === 0}
                          <span
                            class="shrink-0 rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] text-emerald-300"
                          >
                            Newest
                          </span>
                        {/if}
                      </div>
                      <div class="flex items-center gap-1 shrink-0">
                        <button
                          title="Reveal in File Manager"
                          onclick={() => onReveal(file.id)}
                          class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-zinc-700 hover:text-white"
                        >
                          <ExternalLink class="h-3 w-3" />
                        </button>
                        <button
                          title="Move to Trash"
                          onclick={() => onTrash(file.id)}
                          class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-rose-950/60 hover:text-rose-300"
                        >
                          <Trash2 class="h-3 w-3" />
                        </button>
                      </div>
                    </div>
                  {/each}
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {:else if activeTab === 'caches'}
      <div class="p-3 space-y-3 text-xs">
        {#if devCachesLoading}
          <div class="py-8 text-center text-zinc-400">
            Auditing global developer &amp; local AI caches...
          </div>
        {:else if !devCachesReport || devCachesReport.caches.length === 0}
          <div class="py-8 text-center text-zinc-500">
            No global developer or AI model caches detected on this machine.
          </div>
        {:else}
          <div class="flex items-center justify-between text-zinc-400">
            <span>
              Detected <strong class="text-zinc-200">{devCachesReport.caches.length}</strong> global cache(s)
            </span>
            <span class="font-medium text-indigo-300 tabular-nums">
              Total: {formatBytes(devCachesReport.total_bytes)}
            </span>
          </div>

          <table class="w-full border-collapse text-left text-xs">
            <thead class="sticky top-0 bg-zinc-900/95 text-[11px] text-zinc-400">
              <tr>
                <th class="px-3 py-1.5 font-medium">Cache</th>
                <th class="px-3 py-1.5 font-medium">Category</th>
                <th class="px-3 py-1.5 text-right font-medium">Size</th>
                <th class="px-3 py-1.5 font-medium">Cleanup Hint</th>
              </tr>
            </thead>
            <tbody class="divide-y divide-zinc-800/60">
              {#each devCachesReport.caches as cache (cache.path)}
                <tr class="hover:bg-zinc-900/70">
                  <td class="px-3 py-1.5">
                    <div class="font-medium text-zinc-200">{cache.name}</div>
                    <div class="truncate max-w-xs font-mono text-[10px] text-zinc-500">
                      {cache.path}
                    </div>
                  </td>
                  <td class="px-3 py-1.5 text-zinc-400">{cache.category}</td>
                  <td class="px-3 py-1.5 text-right font-mono tabular-nums text-zinc-200">
                    {formatBytes(cache.disk_size)}
                  </td>
                  <td class="px-3 py-1.5 text-[11px] text-zinc-400">{cache.cleanup_hint}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </div>
    {:else if activeTab === 'snapshots'}
      <div class="p-3 space-y-3 text-xs">
        <div class="flex items-center justify-between gap-2">
          <span class="text-zinc-400">
            Capture lightweight directory snapshots and compare against your current scan to see
            what grew.
          </span>
          <button
            onclick={onSaveSnapshot}
            disabled={snapshotsLoading}
            class="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-lg bg-teal-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-teal-500 disabled:opacity-50"
          >
            <Camera class="h-3.5 w-3.5" />
            Save Snapshot
          </button>
        </div>

        {#if snapshotsLoading}
          <div class="py-6 text-center text-zinc-400">Loading snapshots...</div>
        {:else if snapshots.length === 0}
          <div class="py-6 text-center text-zinc-500">
            No snapshots saved for this folder yet. Click <strong>Save Snapshot</strong> to create a baseline.
          </div>
        {:else}
          <div class="grid grid-cols-1 gap-3 md:grid-cols-2">
            <div class="space-y-1.5">
              <div class="text-[11px] font-semibold tracking-wider text-zinc-400 uppercase">
                Saved Snapshots ({snapshots.length})
              </div>
              {#each snapshots as snap (snap.id)}
                <div
                  class="flex items-center justify-between gap-2 rounded-lg border border-zinc-800/80 bg-zinc-900/50 px-3 py-2"
                >
                  <div class="min-w-0">
                    <div class="truncate font-mono text-[11px] text-zinc-200">
                      {snap.label || snap.id}
                    </div>
                    <div class="text-[10px] text-zinc-500">
                      {formatBytes(snap.total_disk_bytes)} &middot; {formatCount(snap.total_files)}
                      files &middot; {formatDate(Math.floor(snap.created_at_epoch_ms / 1000))}
                    </div>
                  </div>
                  <button
                    onclick={() => onDiffSnapshot(snap.id)}
                    class="cursor-pointer shrink-0 rounded-md border border-teal-500/30 bg-teal-500/10 px-2.5 py-1 text-[11px] font-medium text-teal-300 hover:bg-teal-500/20"
                  >
                    Compare
                  </button>
                </div>
              {/each}
            </div>

            <div class="space-y-1.5">
              <div class="text-[11px] font-semibold tracking-wider text-zinc-400 uppercase">
                Growth Diff vs Current Scan
              </div>
              {#if !snapshotDiff}
                <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/30 p-4 text-zinc-500">
                  Select <strong>Compare</strong> on any saved snapshot to inspect grown and shrunk folders.
                </div>
              {:else}
                <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 p-3 space-y-2">
                  <div class="flex items-center justify-between text-[11px]">
                    <span class="text-zinc-400">Net Disk Delta</span>
                    <span
                      class="font-mono font-semibold {snapshotDiff.delta_disk_bytes >= 0
                        ? 'text-rose-400'
                        : 'text-emerald-400'}"
                    >
                      {snapshotDiff.delta_disk_bytes >= 0 ? '+' : '-'}{formatBytes(
                        Math.abs(snapshotDiff.delta_disk_bytes),
                      )}
                    </span>
                  </div>

                  {#if snapshotDiff.top_grown.length > 0}
                    <div class="space-y-1">
                      <div class="text-[10px] font-semibold text-rose-400 uppercase">Grown</div>
                      {#each snapshotDiff.top_grown.slice(0, 6) as d (d.rel_path)}
                        <div class="flex items-center justify-between gap-2 font-mono text-[11px]">
                          <span class="truncate text-zinc-300">{d.rel_path}</span>
                          <span class="shrink-0 text-rose-400">
                            +{formatBytes(Math.abs(d.delta_disk_bytes))}
                          </span>
                        </div>
                      {/each}
                    </div>
                  {/if}

                  {#if snapshotDiff.top_shrunk.length > 0}
                    <div class="space-y-1">
                      <div class="text-[10px] font-semibold text-emerald-400 uppercase">Shrunk</div>
                      {#each snapshotDiff.top_shrunk.slice(0, 6) as d (d.rel_path)}
                        <div class="flex items-center justify-between gap-2 font-mono text-[11px]">
                          <span class="truncate text-zinc-300">{d.rel_path}</span>
                          <span class="shrink-0 text-emerald-400">
                            -{formatBytes(Math.abs(d.delta_disk_bytes))}
                          </span>
                        </div>
                      {/each}
                    </div>
                  {/if}

                  {#if snapshotDiff.top_grown.length === 0 && snapshotDiff.top_shrunk.length === 0}
                    <div class="text-zinc-500">No directory size changes detected.</div>
                  {/if}
                </div>
              {/if}
            </div>
          </div>
        {/if}
      </div>
    {:else if activeTab === 'plan'}
      <div class="p-3 space-y-3 text-xs">
        {#if cleanupPlanLoading}
          <div class="py-8 text-center text-zinc-400">
            Building tiered cleanup plan (bloat, duplicates, installers, empty dirs)...
          </div>
        {:else if !cleanupPlan || cleanupPlan.items.length === 0}
          <div class="py-8 text-center text-zinc-500">
            No cleanup recommendations found — this folder looks clean!
          </div>
        {:else}
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex items-center gap-3 text-[11px] tabular-nums">
              <span class="text-emerald-400">Safe: {formatBytes(cleanupPlan.safe_bytes)}</span>
              <span class="text-amber-300">Review: {formatBytes(cleanupPlan.review_bytes)}</span>
              <span class="text-rose-400">Caution: {formatBytes(cleanupPlan.caution_bytes)}</span>
            </div>

            <div class="flex items-center gap-2">
              <button
                onclick={selectAllSafe}
                class="cursor-pointer rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 text-[11px] font-medium text-emerald-300 hover:bg-emerald-500/20"
              >
                Select All Safe
              </button>
              {#if selectedPlanIds.length > 0}
                <button
                  onclick={() => {
                    onBatchTrash([...selectedPlanIds]);
                    selectedPlanIds = [];
                  }}
                  class="inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-amber-600 px-3 py-1 text-[11px] font-medium text-white hover:bg-amber-500"
                >
                  <Trash2 class="h-3 w-3" />
                  Trash {selectedPlanIds.length} ({formatBytes(selectedPlanBytes)})
                </button>
              {/if}
            </div>
          </div>

          <div class="space-y-1">
            {#each cleanupPlan.items as item (item.id)}
              <div
                class="flex items-center justify-between gap-2 rounded-lg border border-zinc-800/70 bg-zinc-900/40 px-2.5 py-1.5 hover:bg-zinc-900/80"
              >
                <div class="flex items-center gap-2.5 min-w-0">
                  <input
                    type="checkbox"
                    checked={selectedPlanIds.includes(item.id)}
                    onchange={() => togglePlanId(item.id)}
                    class="rounded border-zinc-700 bg-zinc-900 accent-emerald-500"
                  />
                  <span
                    class="shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold uppercase {item.tier ===
                    'safe'
                      ? 'bg-emerald-500/15 text-emerald-300'
                      : item.tier === 'review'
                        ? 'bg-amber-500/15 text-amber-300'
                        : 'bg-rose-500/15 text-rose-300'}"
                  >
                    {item.tier}
                  </span>
                  <div class="min-w-0">
                    <div class="truncate font-mono text-[11px] text-zinc-200" title={item.path}>
                      {item.path}
                    </div>
                    <div class="truncate text-[10px] text-zinc-500">{item.reason}</div>
                  </div>
                </div>
                <div class="flex items-center gap-2 shrink-0">
                  <span class="font-mono text-[11px] tabular-nums text-zinc-200">
                    {formatBytes(item.reclaimable_bytes)}
                  </span>
                  <button
                    title="Reveal"
                    onclick={() => onReveal(item.id)}
                    class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-zinc-700 hover:text-white"
                  >
                    <ExternalLink class="h-3 w-3" />
                  </button>
                  <button
                    title="Move to Trash"
                    onclick={() => onTrash(item.id)}
                    class="cursor-pointer rounded p-1 text-zinc-400 hover:bg-rose-950/60 hover:text-rose-300"
                  >
                    <Trash2 class="h-3 w-3" />
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {:else if activeTab === 'analytics'}
      <div class="p-3 space-y-3 text-xs">
        {#if analyticsLoading}
          <div class="py-8 text-center text-zinc-400">Computing storage analytics...</div>
        {:else if !storageAnalytics}
          <div class="py-8 text-center text-zinc-500">No analytics data available.</div>
        {:else}
          <div class="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 px-3 py-2">
              <div class="text-[10px] uppercase tracking-wide text-zinc-500">On Disk</div>
              <div class="mt-0.5 font-mono text-sm font-semibold text-zinc-100 tabular-nums">
                {formatBytes(storageAnalytics.total_disk_bytes)}
              </div>
            </div>
            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 px-3 py-2">
              <div class="text-[10px] uppercase tracking-wide text-zinc-500">Logical Size</div>
              <div class="mt-0.5 font-mono text-sm font-semibold text-zinc-200 tabular-nums">
                {formatBytes(storageAnalytics.total_logical_bytes)}
              </div>
            </div>
            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 px-3 py-2">
              <div class="text-[10px] uppercase tracking-wide text-zinc-500">Cluster Slack</div>
              <div class="mt-0.5 font-mono text-sm font-semibold text-amber-300 tabular-nums">
                {formatBytes(storageAnalytics.total_slack_bytes)}
                <span class="text-[10px] font-normal text-zinc-400">
                  ({storageAnalytics.slack_percent.toFixed(1)}%)
                </span>
              </div>
            </div>
            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/50 px-3 py-2">
              <div class="text-[10px] uppercase tracking-wide text-zinc-500">Files / Dirs</div>
              <div class="mt-0.5 font-mono text-sm font-semibold text-sky-300 tabular-nums">
                {formatCount(storageAnalytics.total_files)} / {formatCount(
                  storageAnalytics.total_dirs,
                )}
              </div>
            </div>
          </div>

          <div class="grid grid-cols-1 gap-3 lg:grid-cols-3">
            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-2.5 space-y-1.5">
              <div class="text-[11px] font-semibold text-zinc-300">File Age Distribution</div>
              {#each storageAnalytics.age_buckets as bucket (bucket.label)}
                {@const bBytes = metric === 'disk' ? bucket.disk_bytes : bucket.logical_bytes}
                <div class="space-y-0.5">
                  <div class="flex items-center justify-between text-[11px]">
                    <span class="text-zinc-300">{bucket.label}</span>
                    <span class="font-mono tabular-nums text-zinc-400">
                      {formatBytes(bBytes)} ({bucket.percent.toFixed(1)}%) · {formatCount(
                        bucket.file_count,
                      )}
                    </span>
                  </div>
                  <div class="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
                    <div
                      class="h-full rounded-full bg-sky-500"
                      style="width: {Math.max(bucket.percent, bucket.file_count > 0 ? 1 : 0)}%"
                    ></div>
                  </div>
                </div>
              {/each}
            </div>

            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-2.5 space-y-1.5">
              <div class="text-[11px] font-semibold text-zinc-300">
                File Size Distribution &amp; Slack
              </div>
              {#each storageAnalytics.size_buckets as bucket (bucket.label)}
                {@const bBytes = metric === 'disk' ? bucket.disk_bytes : bucket.logical_bytes}
                <div class="space-y-0.5">
                  <div class="flex items-center justify-between text-[11px]">
                    <span class="text-zinc-300">{bucket.label}</span>
                    <span class="font-mono tabular-nums text-zinc-400">
                      {formatBytes(bBytes)} ({bucket.percent.toFixed(1)}%) · {formatCount(
                        bucket.file_count,
                      )}
                    </span>
                  </div>
                  <div class="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
                    <div
                      class="h-full rounded-full bg-purple-500"
                      style="width: {Math.max(bucket.percent, bucket.file_count > 0 ? 1 : 0)}%"
                    ></div>
                  </div>
                </div>
              {/each}
            </div>

            <div class="rounded-lg border border-zinc-800/80 bg-zinc-900/40 p-2.5 space-y-1">
              <div class="text-[11px] font-semibold text-zinc-300">
                Top Extensions <span class="font-normal text-zinc-500">(click to filter)</span>
              </div>
              <div class="max-h-44 overflow-y-auto space-y-1 pr-1">
                {#each storageAnalytics.top_extensions as ext (ext.extension)}
                  {@const eBytes = metric === 'disk' ? ext.disk_bytes : ext.logical_bytes}
                  <button
                    onclick={() => onSearchExtension(ext.extension)}
                    class="flex w-full cursor-pointer items-center justify-between rounded px-1.5 py-1 text-left text-[11px] hover:bg-zinc-800/80"
                  >
                    <span class="font-mono font-medium text-amber-300">{ext.extension}</span>
                    <span class="font-mono tabular-nums text-zinc-400">
                      {formatBytes(eBytes)} ({ext.percent.toFixed(1)}%) · {formatCount(
                        ext.file_count,
                      )}
                    </span>
                  </button>
                {/each}
              </div>
            </div>
          </div>
        {/if}
      </div>
    {/if}
  </div>
</div>
