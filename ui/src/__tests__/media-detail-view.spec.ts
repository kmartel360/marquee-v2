import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { createMemoryHistory, createRouter } from 'vue-router';
import { i18n } from '@/i18n';
import MediaDetailView from '@/views/media/MediaDetailView.vue';
import { useAuthStore } from '@/stores/auth';
import { useShellStore } from '@/stores/shell';

const getMediaMock = vi.fn();
const deleteMediaMock = vi.fn().mockResolvedValue(undefined);
const listTargetsMock = vi.fn();
const getTargetMock = vi.fn();
const deleteTargetMock = vi.fn().mockResolvedValue(undefined);
const interactiveSearchMock = vi.fn();
const previewOrganizeMock = vi.fn();
const applyOrganizeMock = vi.fn().mockResolvedValue({ job_id: '88' });
const applyMonitorPresetMock = vi.fn().mockResolvedValue({});
const assignFileEpisodesMock = vi.fn().mockResolvedValue(undefined);

vi.mock('@/api/media', () => ({
  getMedia: (...args: unknown[]) => getMediaMock(...args),
  deleteMedia: (...args: unknown[]) => deleteMediaMock(...args),
  lookupMedia: vi.fn().mockResolvedValue([]),
  refreshMediaMetadata: vi.fn().mockResolvedValue({}),
  rematchMediaItem: vi.fn().mockResolvedValue({}),
  rescanMedia: vi.fn().mockResolvedValue({ job_id: '77' }),
  deleteMediaFile: vi.fn().mockResolvedValue({}),
  assignFileEpisodes: (...args: unknown[]) => assignFileEpisodesMock(...args),
  upsertMovie: vi.fn().mockResolvedValue({}),
  upsertSeries: vi.fn().mockResolvedValue({}),
}));

vi.mock('@/api/targets', () => ({
  listTargets: (...args: unknown[]) => listTargetsMock(...args),
  getTarget: (...args: unknown[]) => getTargetMock(...args),
  createTarget: vi.fn(),
  updateTarget: vi.fn(),
  deleteTarget: (...args: unknown[]) => deleteTargetMock(...args),
  applyMonitorPreset: (...args: unknown[]) => applyMonitorPresetMock(...args),
  setSeasonMonitoring: vi.fn().mockResolvedValue({}),
  setEpisodesMonitoring: vi.fn().mockResolvedValue({}),
}));

vi.mock('@/api/acquisition', () => ({
  automaticSearch: vi.fn().mockResolvedValue({
    version_target_id: '100',
    query_used: 'Dune 2021',
    indexers_queried: 2,
    indexer_errors: [],
    releases: [],
  }),
  interactiveSearch: (...args: unknown[]) => interactiveSearchMock(...args),
  grabRelease: vi.fn().mockResolvedValue({ outcome: 'grabbed' }),
  listHistory: vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, page_size: 25, has_more: false }),
}));

vi.mock('@/api/mediaManagement', () => ({
  getMediaManagementConfig: vi.fn().mockResolvedValue({
    read_only_mode: false,
    recycle_bin_path: '/data/.recycle',
  }),
  previewOrganize: (...args: unknown[]) => previewOrganizeMock(...args),
  applyOrganize: (...args: unknown[]) => applyOrganizeMock(...args),
}));

vi.mock('@/api/quality', () => ({
  listQualityProfiles: vi.fn().mockResolvedValue([{ id: '1', name: '4K Remux' }]),
}));

vi.mock('@/api/tags', () => ({
  listTags: vi.fn().mockResolvedValue([{ id: '1', name: 'uhd' }]),
}));

const sampleMovie = {
  id: '42',
  media_type: 'movie',
  title: 'Dune',
  sort_title: 'dune',
  year: 2021,
  status: 'released',
  overview: 'A mythic and emotionally charged hero journey.',
  runtime_mins: 155,
  content_rating: 'PG-13',
  poster_url: null,
  backdrop_url: null,
  collection_id: null,
  original_language: 'en',
  last_metadata_sync_at: '2026-01-02T00:00:00Z',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-02T00:00:00Z',
  genres: [{ id: '1', name: 'Sci-Fi' }],
  external_ids: [
    { provider: 'tmdb_movie', external_id: '438631' },
    { provider: 'imdb', external_id: 'tt1160419' },
  ],
  aliases: [],
  movie_details: {
    in_cinemas_date: '2021-10-22',
    digital_release_date: '2021-12-03',
    physical_release_date: '2022-01-11',
  },
  series_details: null,
  seasons: [],
};

const sampleTarget = {
  summary: {
    id: '100',
    media_item_id: '42',
    library_id: '1',
    root_folder_id: '1',
    label: '4K Remux',
    edition: 'IMAX',
    folder_path: '/movies/Dune (2021)',
    monitored: true,
    quality_profile_id: '1',
    minimum_availability: 'released',
    monitor_preset: 'all',
    use_season_folders: true,
    source_kind: 'manual',
    tag_ids: ['1'],
    file_count: 1,
    total_size_bytes: 64_000_000_000,
    available_episode_count: 0,
    monitored_episode_count: 0,
    missing_monitored_count: 0,
    best_resolution: '2160p',
    best_hdr: 'DV',
    cutoff_met: true,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  },
  files: [
    {
      id: '500',
      version_target_id: '100',
      relative_path: 'Dune (2021) [Remux-2160p][DV][TrueHD Atmos 7.1]-FraMeSToR.mkv',
      original_filename: null,
      size_bytes: 64_000_000_000,
      resolution: '2160p',
      quality_source: 'Remux',
      quality_tier: 'Bluray-2160p Remux',
      hdr_format: 'DV',
      video_codec: 'HEVC',
      audio_codec: 'TrueHD Atmos',
      audio_channels: '7.1',
      release_group: 'FraMeSToR',
      edition: 'IMAX',
      custom_format_score: 2450,
      episode_ids: [],
      discovered_at: '2026-01-01T00:00:00Z',
    },
  ],
  episodes: [],
};

describe('MediaDetailView', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    getMediaMock.mockReset().mockResolvedValue(sampleMovie);
    listTargetsMock.mockReset().mockResolvedValue({
      items: [sampleTarget.summary],
      total: 1,
      page: 1,
      page_size: 100,
      has_more: false,
    });
    getTargetMock.mockReset().mockResolvedValue(sampleTarget);
    interactiveSearchMock.mockReset().mockResolvedValue({
      version_target_id: '100',
      query_used: 'Dune 2021',
      has_quality_profile: true,
      indexers_queried: 1,
      indexer_errors: [],
      releases: [
        {
          guid: 'rel-1',
          indexer_id: '1',
          indexer_name: 'BTN',
          protocol: 'torrent',
          title: 'Dune.2021.2160p.UHD.BluRay.REMUX.DV-FraMeSToR',
          download_url_redacted: 'https://example.invalid/dl/1',
          quality: 'Remux-2160p',
          quality_rank: 0,
          custom_format_score: 2500,
          matched_formats: [{ name: 'DV HDR10', score: 1500 }],
          accepted: true,
          rejection_reasons: [],
          flags: [],
          is_freeleech: true,
          is_blocklisted: false,
          is_season_pack: false,
          is_upgrade: false,
          matched_episode_ids: [],
          size_bytes: 65_000_000_000,
          seeders: 42,
          leechers: 7,
          peers: 49,
          age_hours: 12,
        },
      ],
    });
    previewOrganizeMock.mockReset().mockResolvedValue([
      {
        media_file_id: '500',
        current_relative_path: 'Dune.mkv',
        proposed_relative_path: 'Dune (2021).mkv',
        changed: true,
      },
    ]);
  });

  async function mountDetail() {
    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/media/:id', component: MediaDetailView, props: true },
        { path: '/library/:id', component: { template: '<div />' } },
        { path: '/collections', component: { template: '<div />' } },
        { path: '/', component: { template: '<div />' } },
      ],
    });
    await router.push('/media/42');
    await router.isReady();

    const auth = useAuthStore();
    auth.principal = {
      user_id: 'u1',
      username: 'admin',
      email: null,
      roles: ['Admin'],
      permissions: ['library.view', 'library.manage', 'system.settings'],
    };

    const shell = useShellStore();
    shell.libraries = [
      {
        id: '1',
        name: 'Movies',
        media_type: 'movie',
        enabled: true,
        item_count: 1,
        root_folders: [{ id: '1', library_id: '1', path: '/movies', free_space_bytes: null, total_space_bytes: null }],
        default_tags: [],
        default_monitor_preset: 'all',
        default_minimum_availability: 'released',
        default_use_season_folders: true,
        monitor_on_scan: true,
        scan_quality_profile_mode: 'library_default',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
      },
    ];

    const wrapper = mount(MediaDetailView, {
      props: { id: '42' },
      global: { plugins: [i18n, router] },
    });
    await flushPromises();
    return { wrapper, shell, router };
  }

  it('renders hero, version targets, owned file specs, and metadata rail', async () => {
    const { wrapper, shell } = await mountDetail();

    expect(wrapper.text()).toContain('Dune');
    expect(wrapper.text()).toContain('4K Remux');
    expect(wrapper.text()).toContain('FraMeSToR');
    expect(wrapper.text()).toContain('CF +2450');
    expect(wrapper.text()).toContain('TMDB #438631');
    expect(shell.pageContext).toEqual({ section: 'Movies', title: 'Dune' });
  });

  it('opens interactive release picker and displays scored releases', async () => {
    const { wrapper } = await mountDetail();
    const interactiveBtn = wrapper
      .findAll('button')
      .find((b) => b.text().includes('Interactive Search'));
    expect(interactiveBtn).toBeDefined();

    await interactiveBtn!.trigger('click');
    await flushPromises();

    expect(interactiveSearchMock).toHaveBeenCalledWith(
      expect.objectContaining({ version_target_id: '100' }),
      expect.any(AbortSignal),
    );
    expect(document.body.textContent).toContain('Dune.2021.2160p.UHD.BluRay.REMUX.DV-FraMeSToR');
    expect(document.body.textContent).toContain('DV HDR10 (+1500)');
    expect(document.body.textContent).toContain('Seed / Leech');
    expect(document.body.textContent).toMatch(/42\s*\/\s*7/);
    wrapper.unmount();
  });

  it('displays unscored interactive search results when target has no quality profile', async () => {
    interactiveSearchMock.mockResolvedValueOnce({
      version_target_id: '100',
      query_used: 'Dune 2021',
      has_quality_profile: false,
      indexers_queried: 1,
      indexer_errors: [],
      releases: [
        {
          guid: 'rel-unscored',
          indexer_id: '1',
          indexer_name: 'BTN',
          protocol: 'torrent',
          title: 'Dune.2021.1080p.WEB-DL-GRP',
          download_url_redacted: 'https://example.invalid/dl/2',
          quality: 'WEBDL-1080p',
          quality_rank: null,
          custom_format_score: 0,
          matched_formats: [],
          accepted: true,
          rejection_reasons: [],
          flags: [],
          is_freeleech: false,
          is_blocklisted: false,
          is_season_pack: false,
          is_upgrade: false,
          matched_episode_ids: [],
          size_bytes: 8_000_000_000,
          seeders: 18,
          leechers: 4,
          peers: 22,
          age_hours: 6,
        },
      ],
    });

    const { wrapper } = await mountDetail();
    const interactiveBtn = wrapper
      .findAll('button')
      .find((b) => b.text().includes('Interactive Search'));
    await interactiveBtn!.trigger('click');
    await flushPromises();

    expect(document.body.textContent).toContain('No quality profile · unscored');
    expect(document.body.textContent).toContain('Dune.2021.1080p.WEB-DL-GRP');
    expect(document.body.textContent).toMatch(/18\s*\/\s*4/);
    wrapper.unmount();
  });

  it('opens organize/rename drawer and shows proposed diff', async () => {
    const { wrapper } = await mountDetail();
    const organizeBtn = wrapper
      .findAll('button')
      .find((b) => b.text().includes('Organize / Rename'));
    expect(organizeBtn).toBeDefined();

    await organizeBtn!.trigger('click');
    await flushPromises();

    expect(previewOrganizeMock).toHaveBeenCalledWith('100');
    expect(document.body.textContent).toContain('Dune (2021).mkv');
    wrapper.unmount();
  });

  it('hides version delete when only 1 version exists and deletes entire title from hero with safe default', async () => {
    deleteMediaMock.mockClear();
    const { wrapper, router } = await mountDetail();

    // Option A: single version hides per-version delete button
    expect(wrapper.find('button[aria-label="Delete version"]').exists()).toBe(false);

    // Top-right Delete opens Delete Title modal with safe default (deleteFiles = false)
    const heroDeleteBtn = wrapper.find('button[title="Delete title from library"]');
    expect(heroDeleteBtn.exists()).toBe(true);
    await heroDeleteBtn.trigger('click');
    await flushPromises();

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Delete 'Dune' from Library");
    const checkboxes = Array.from(dialog!.querySelectorAll('input[type="checkbox"]')) as HTMLInputElement[];
    expect(checkboxes[0].checked).toBe(false);
    expect(checkboxes[1].checked).toBe(false);

    const confirmBtn = Array.from(dialog!.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Delete Title'),
    );
    confirmBtn!.click();
    await flushPromises();

    expect(deleteMediaMock).toHaveBeenCalledWith('42', {
      deleteFiles: false,
      addImportExclusion: false,
    });
    expect(router.currentRoute.value.path).toBe('/library/1');
    wrapper.unmount();
  });

  it('shows per-version delete when 2+ versions exist and deletes only that version', async () => {
    deleteTargetMock.mockClear();
    const secondTarget = {
      ...sampleTarget,
      summary: { ...sampleTarget.summary, id: '101', label: '1080p WEB' },
      files: [],
    };
    listTargetsMock.mockResolvedValueOnce({
      items: [sampleTarget.summary, secondTarget.summary],
      total: 2,
      page: 1,
      page_size: 25,
      has_more: false,
    });
    getTargetMock.mockImplementation((id: string) =>
      Promise.resolve(id === '101' ? secondTarget : sampleTarget),
    );

    const { wrapper } = await mountDetail();

    const versionDeleteBtn = wrapper.find('button[aria-label="Delete version"]');
    expect(versionDeleteBtn.exists()).toBe(true);
    await versionDeleteBtn.trigger('click');
    await flushPromises();

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain("Delete Version '4K Remux'");
    const confirmBtn = Array.from(dialog!.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Delete Version'),
    );
    confirmBtn!.click();
    await flushPromises();

    expect(deleteTargetMock).toHaveBeenCalledWith('100', { deleteFiles: false });
    wrapper.unmount();
  });

  it('omits duplicate folder path in version targets box and uses Unmonitored instead of Paused', async () => {
    const unmonitoredTarget = {
      ...sampleTarget,
      summary: { ...sampleTarget.summary, monitored: false },
    };
    listTargetsMock.mockResolvedValueOnce({
      items: [unmonitoredTarget.summary],
      total: 1,
      page: 1,
      page_size: 100,
      has_more: false,
    });
    getTargetMock.mockResolvedValueOnce(unmonitoredTarget);

    const { wrapper } = await mountDetail();

    expect(wrapper.text()).not.toContain('/movies/Dune (2021)');
    expect(wrapper.text()).toContain('Dune (2021) [Remux-2160p][DV][TrueHD Atmos 7.1]-FraMeSToR.mkv');
    expect(wrapper.text()).toContain('Unmonitored');
    expect(wrapper.text()).not.toContain('Paused');
    wrapper.unmount();
  });

  it('hero Organize / Rename previews and applies across all versions while per-version Organize stays scoped', async () => {
    applyOrganizeMock.mockClear().mockResolvedValue({ job_id: '89' });
    const secondTarget = {
      ...sampleTarget,
      summary: { ...sampleTarget.summary, id: '101', label: '1080p WEB' },
      files: [
        {
          ...sampleTarget.files[0],
          id: '501',
          version_target_id: '101',
          relative_path: 'Dune.1080p.mkv',
        },
      ],
    };
    listTargetsMock.mockResolvedValueOnce({
      items: [sampleTarget.summary, secondTarget.summary],
      total: 2,
      page: 1,
      page_size: 100,
      has_more: false,
    });
    getTargetMock.mockImplementation((id: string) =>
      Promise.resolve(id === '101' ? secondTarget : sampleTarget),
    );
    previewOrganizeMock.mockImplementation((targetId: string) => {
      if (targetId === '100') {
        return Promise.resolve([
          {
            media_file_id: '500',
            current_relative_path: 'Dune (2021) [Remux-2160p].mkv',
            proposed_relative_path: 'Dune (2021) [Remux-2160p].mkv',
            changed: false,
          },
        ]);
      }
      return Promise.resolve([
        {
          media_file_id: '501',
          current_relative_path: 'Dune.1080p.mkv',
          proposed_relative_path: 'Dune (2021) [WEBDL-1080p].mkv',
          changed: true,
        },
      ]);
    });

    const { wrapper } = await mountDetail();

    // Top-level Organize / Rename should check both versions
    const heroOrganizeBtn = wrapper
      .findAll('button')
      .find((b) => b.text().includes('Organize / Rename'));
    expect(heroOrganizeBtn).toBeDefined();
    await heroOrganizeBtn!.trigger('click');
    await flushPromises();

    expect(previewOrganizeMock).toHaveBeenCalledWith('100');
    expect(previewOrganizeMock).toHaveBeenCalledWith('101');
    expect(document.body.textContent).toContain('All 2 versions');
    expect(document.body.textContent).toContain('Dune (2021) [WEBDL-1080p].mkv');

    const applyBtn = Array.from(document.body.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Apply Rename (1)'),
    );
    expect(applyBtn).toBeDefined();
    applyBtn!.click();
    await flushPromises();

    // Only target 101 had a changed file
    expect(applyOrganizeMock).toHaveBeenCalledTimes(1);
    expect(applyOrganizeMock).toHaveBeenCalledWith('101');

    // Close drawer, then click per-version Organize in VersionTargetStrip (active target 100)
    const closeBtn = Array.from(document.body.querySelectorAll('button')).find(
      (b) => b.textContent?.trim() === 'Close',
    );
    closeBtn!.click();
    await flushPromises();

    previewOrganizeMock.mockClear();
    const versionOrganizeBtn = wrapper
      .findAll('button')
      .find((b) => b.text().trim() === 'Organize');
    expect(versionOrganizeBtn).toBeDefined();
    await versionOrganizeBtn!.trigger('click');
    await flushPromises();

    expect(previewOrganizeMock).toHaveBeenCalledTimes(1);
    expect(previewOrganizeMock).toHaveBeenCalledWith('100');
    wrapper.unmount();
  });

  it('supports multi-library ?target= selection, library badges, and multi-library Hero delete modal', async () => {
    deleteTargetMock.mockClear();
    deleteMediaMock.mockClear();

    const fourKTarget = {
      ...sampleTarget,
      summary: {
        ...sampleTarget.summary,
        id: '101',
        library_id: '2',
        root_folder_id: '2',
        label: '4K Movies',
        folder_path: 'Dune (2021)',
      },
      files: [],
    };
    listTargetsMock.mockResolvedValueOnce({
      items: [sampleTarget.summary, fourKTarget.summary],
      total: 2,
      page: 1,
      page_size: 100,
      has_more: false,
    });
    getTargetMock.mockImplementation((id: string) =>
      Promise.resolve(id === '101' ? fourKTarget : sampleTarget),
    );

    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/media/:id', component: MediaDetailView, props: true },
        { path: '/library/:id', component: { template: '<div />' } },
        { path: '/', component: { template: '<div />' } },
      ],
    });
    await router.push('/media/42?target=101');
    await router.isReady();

    const auth = useAuthStore();
    auth.principal = {
      user_id: 'u1',
      username: 'admin',
      email: null,
      roles: ['Admin'],
      permissions: ['library.view', 'library.manage', 'system.settings'],
    };

    const shell = useShellStore();
    shell.libraries = [
      {
        id: '1',
        name: 'Movies',
        media_type: 'movie',
        enabled: true,
        item_count: 1,
        root_folders: [{ id: '1', library_id: '1', path: '/mnt/media/movies', is_default: true, free_space_bytes: null, total_space_bytes: null }],
        default_tags: [],
        default_monitor_preset: 'all',
        default_minimum_availability: 'released',
        default_use_season_folders: true,
        monitor_on_scan: true,
        scan_quality_profile_mode: 'library_default',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
      },
      {
        id: '2',
        name: '4K Movies',
        media_type: 'movie',
        enabled: true,
        item_count: 1,
        root_folders: [{ id: '2', library_id: '2', path: '/mnt/media/4k', is_default: true, free_space_bytes: null, total_space_bytes: null }],
        default_tags: [],
        default_monitor_preset: 'all',
        default_minimum_availability: 'released',
        default_use_season_folders: true,
        monitor_on_scan: true,
        scan_quality_profile_mode: 'library_default',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
      },
    ];

    const wrapper = mount(MediaDetailView, {
      props: { id: '42' },
      global: { plugins: [i18n, router] },
    });
    await flushPromises();

    // ?target=101 selects 4K Movies copy and updates breadcrumb
    expect(shell.pageContext).toEqual({ section: '4K Movies', title: 'Dune' });
    expect(wrapper.text()).toContain('Movies');
    expect(wrapper.text()).toContain('4K Movies');
    expect(wrapper.text()).toContain('/mnt/media/4k/Dune (2021)');

    // Hero Delete opens multi-library scope modal defaulting to active copy only
    const heroDeleteBtn = wrapper.find('button[title="Delete title from library"]');
    await heroDeleteBtn.trigger('click');
    await flushPromises();

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain('Remove from 4K Movies only');
    expect(dialog?.textContent).toContain('Delete title from all libraries (2 versions)');

    const confirmBtn = Array.from(dialog!.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Remove Copy'),
    );
    confirmBtn!.click();
    await flushPromises();

    expect(deleteTargetMock).toHaveBeenCalledWith('101', { deleteFiles: false });
    expect(deleteMediaMock).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it('renders v1-style TV season & episode layout with filter, preset, spec strip, and air date pill', async () => {
    getMediaMock.mockResolvedValueOnce({
      id: '99',
      media_type: 'series',
      title: 'Severance',
      sort_title: 'severance',
      original_title: 'Severance',
      year: 2022,
      overview: 'Work-life balance taken literally.',
      status: 'continuing',
      runtime_minutes: 50,
      tmdb_id: 95396,
      imdb_id: 'tt11280740',
      tvdb_id: 371980,
      poster_url: null,
      backdrop_url: null,
      genres: ['Drama', 'Sci-Fi'],
      aliases: [],
      external_ids: [],
      seasons: [
        {
          id: 's1',
          season_number: 1,
          name: 'Season 1',
          air_date: '2022-02-18',
          episodes: [
            {
              id: 'ep1',
              season_number: 1,
              episode_number: 1,
              absolute_number: null,
              title: 'Good News About Hell',
              air_date: '2022-02-18',
              air_timestamp: '2022-02-18T05:00:00Z',
            },
            {
              id: 'ep2',
              season_number: 1,
              episode_number: 2,
              absolute_number: null,
              title: 'Half Loop',
              air_date: '2022-02-18',
              air_timestamp: '2022-02-18T05:00:00Z',
            },
          ],
        },
      ],
      created_at: '2025-01-01T00:00:00Z',
      updated_at: '2025-01-01T00:00:00Z',
    });

    const seriesTarget = {
      summary: {
        id: '200',
        media_item_id: '99',
        library_id: '2',
        root_folder_id: '2',
        label: 'Default',
        edition: null,
        folder_path: '/mnt/tv/Severance (2022)',
        quality_profile_id: '1',
        monitored: true,
        monitor_preset: 'all',
        minimum_availability: 'released',
        use_season_folders: true,
        source_kind: 'manual',
        file_count: 1,
        total_size_bytes: 4_500_000_000,
        owned_episodes: 1,
        monitored_episodes: 2,
        cutoff_met: false,
        tag_ids: [],
        routing_mode: 'auto',
      },
      files: [
        {
          id: '501',
          version_target_id: '200',
          relative_path: 'Season 01/Severance.S01E01.1080p.WEB-DL.DDP5.1.H.265-NTb.mkv',
          original_filename: null,
          size_bytes: 4_500_000_000,
          quality_tier: 'WEBDL-1080p',
          resolution: '1080p',
          quality_source: 'WEBDL',
          video_codec: 'HEVC',
          audio_codec: 'DDP',
          audio_channels: '5.1',
          hdr_format: 'Dolby Vision',
          release_group: 'NTb',
          edition: null,
          custom_format_score: 250,
          episode_ids: ['ep1'],
          discovered_at: '2025-01-02T00:00:00Z',
        },
      ],
      episodes: [
        { episode_id: 'ep1', monitored: true, has_file: true, cutoff_met: true },
        { episode_id: 'ep2', monitored: true, has_file: false, cutoff_met: false },
      ],
    };

    listTargetsMock.mockResolvedValueOnce({
      items: [seriesTarget.summary],
      total: 1,
      page: 1,
      page_size: 100,
      has_more: false,
    });
    getTargetMock.mockResolvedValueOnce(seriesTarget);

    const { wrapper } = await mountDetail();

    // Incomplete Season 1 auto-expands, showing on-disk ratio, S01E01 code, spec strip, and Missing state
    expect(wrapper.text()).toContain('1 / 2 on disk');
    expect(wrapper.text()).toContain('S01E01');
    expect(wrapper.text()).toContain('Good News About Hell');
    expect(wrapper.text()).toContain('WEBDL-1080p');
    expect(wrapper.text()).toContain('Dolby Vision');
    expect(wrapper.text()).toContain('-NTb');
    expect(wrapper.text()).toContain('CF +250');
    expect(wrapper.text()).toContain('S01E02');
    expect(wrapper.text()).toContain('Half Loop');
    expect(wrapper.text()).toContain('Missing');
    // Matched episode files are shown inline, not duplicated in an Owned Files ledger above
    expect(wrapper.text()).not.toContain('OWNED FILES');

    // Filter to Missing hides S01E01
    const missingBtn = wrapper.findAll('button').find((b) => b.text().trim() === 'Missing');
    await missingBtn!.trigger('click');
    await flushPromises();
    expect(wrapper.text()).not.toContain('Good News About Hell');
    expect(wrapper.text()).toContain('Half Loop');

    // Monitor preset change calls applyMonitorPreset
    const presetSelect = wrapper.find('select[aria-label="Monitor preset"]');
    await presetSelect.setValue('future');
    await flushPromises();
    expect(applyMonitorPresetMock).toHaveBeenCalledWith('200', { preset: 'future' });

    wrapper.unmount();
  });
});
