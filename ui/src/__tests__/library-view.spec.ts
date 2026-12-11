import { describe, expect, it, vi, beforeEach } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { createRouter, createMemoryHistory } from 'vue-router';
import { i18n } from '@/i18n';
import LibraryView from '@/views/library/LibraryView.vue';
import { useAuthStore } from '@/stores/auth';

const browseMock = vi.fn();

vi.mock('@/api/libraries', () => ({
  browseLibrary: (...args: unknown[]) => browseMock(...args),
  scanLibrary: vi.fn().mockResolvedValue({ job_id: '1', kind: 'library_scan', deduplicated: false }),
  listLibraries: vi.fn().mockResolvedValue([]),
  listVirtualLibraries: vi.fn().mockResolvedValue([]),
}));

vi.mock('@/api/media', () => ({
  listGenres: vi.fn().mockResolvedValue([{ id: '1', name: 'Sci-Fi' }]),
  getMedia: vi.fn().mockResolvedValue({ id: '10', title: 'Arrival', overview: 'First contact.' }),
  rescanMedia: vi.fn().mockResolvedValue({ job_id: '2' }),
}));

vi.mock('@/api/quality', () => ({
  listQualityProfiles: vi.fn().mockResolvedValue([{ id: '1', name: '4K Remux' }]),
}));

vi.mock('@/api/tags', () => ({
  listTags: vi.fn().mockResolvedValue([{ id: '1', name: '4k' }]),
}));

vi.mock('@/api/targets', () => ({
  getTarget: vi.fn().mockResolvedValue({
    summary: { id: '100', monitored: true },
    files: [],
    episodes: [],
  }),
  updateTarget: vi.fn(),
  bulkEditTargets: vi.fn().mockResolvedValue([]),
}));

const sampleBrowse = {
  items: [
    {
      version_target_id: '100',
      media_item_id: '10',
      library_id: '1',
      media_type: 'movie',
      title: 'Arrival',
      sort_title: 'arrival',
      year: 2016,
      status: 'released',
      poster_url: null,
      label: 'Default',
      monitored: true,
      quality_profile_id: '1',
      file_count: 1,
      total_size_bytes: 24_000_000_000,
      monitored_episode_count: 0,
      available_episode_count: 0,
      missing_monitored_count: 0,
      best_resolution: '2160p',
      best_hdr: 'DV',
      cutoff_met: true,
      created_at: '2026-01-01T00:00:00Z',
    },
  ],
  total: 1,
  page: 1,
  page_size: 60,
  has_more: false,
  facets: {
    media_types: [{ value: 'movie', count: 1 }],
    resolutions: [{ value: '2160p', count: 1 }],
    hdr_formats: [{ value: 'DV', count: 1 }],
    statuses: [{ value: 'released', count: 1 }],
    monitored_count: 1,
    unmonitored_count: 0,
  },
  scrubber: [{ letter: 'A', count: 1, offset: 0 }],
};

describe('LibraryView', () => {
  function mockMatchMedia(width: number): void {
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      configurable: true,
      value: vi.fn().mockImplementation((query: string) => {
        const match = query.match(/min-width:\s*(\d+)px/);
        const minWidth = match ? Number(match[1]) : 0;
        return {
          matches: width >= minWidth,
          media: query,
          onchange: null,
          addListener: vi.fn(),
          removeListener: vi.fn(),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
          dispatchEvent: vi.fn(),
        };
      }),
    });
  }

  beforeEach(() => {
    setActivePinia(createPinia());
    localStorage.clear();
    browseMock.mockReset();
    browseMock.mockResolvedValue(sampleBrowse);
    mockMatchMedia(1280);
  });

  it('renders Obi Shelf, switches to Ledger, and triggers quick status filter', async () => {
    const auth = useAuthStore();
    auth.adoptPrincipal({
      user_id: '00000000-0000-0000-0000-000000000001',
      username: 'admin',
      email: 'admin@test.local',
      roles: ['Admin'],
      permissions: ['library.view', 'library.manage'],
    });

    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/library/:libraryId', component: LibraryView },
        { path: '/media/:id', component: { template: '<div />' } },
      ],
    });
    await router.push('/library/1');
    await router.isReady();

    const wrapper = mount(LibraryView, {
      props: { libraryId: '1', virtualLibraryId: null },
      global: { plugins: [i18n, router] },
    });

    await flushPromises();
    expect(browseMock).toHaveBeenCalledTimes(1);
    expect(wrapper.text()).toContain('Arrival');
    expect(wrapper.text()).toContain('2160p DV');

    // Switch to Ledger table view
    const ledgerBtn = wrapper.find('button[title="Ledger Table"]');
    await ledgerBtn.trigger('click');
    expect(wrapper.find('table').exists()).toBe(true);

    // Click "Missing" quick status filter
    const missingBtn = wrapper.findAll('button').find((b) => b.text() === 'Missing');
    expect(missingBtn).toBeDefined();
    await missingBtn!.trigger('click');
    await flushPromises();

    const lastQuery = browseMock.mock.calls.at(-1)?.[0];
    expect(lastQuery).toMatchObject({
      library_id: 1,
      monitored: true,
      has_file: false,
    });
  });

  it('navigates directly to full details on desktop when clicking a media title', async () => {
    mockMatchMedia(1280);

    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/library/:libraryId', component: LibraryView },
        { path: '/media/:id', component: { template: '<div />' } },
      ],
    });
    await router.push('/library/1');
    await router.isReady();

    const wrapper = mount(LibraryView, {
      props: { libraryId: '1', virtualLibraryId: null },
      global: { plugins: [i18n, router] },
    });

    await flushPromises();
    await wrapper.find('article[role="button"]').trigger('click');
    await flushPromises();

    expect(router.currentRoute.value.path).toBe('/media/10');
    expect(document.body.querySelector('[role="dialog"]')).toBeNull();
    wrapper.unmount();
  });

  it('opens the bottom quick-inspector card on mobile when clicking a media title', async () => {
    mockMatchMedia(390);

    const router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/library/:libraryId', component: LibraryView },
        { path: '/media/:id', component: { template: '<div />' } },
      ],
    });
    await router.push('/library/1');
    await router.isReady();

    const wrapper = mount(LibraryView, {
      props: { libraryId: '1', virtualLibraryId: null },
      global: { plugins: [i18n, router] },
    });

    await flushPromises();
    await wrapper.find('article[role="button"]').trigger('click');
    await flushPromises();

    expect(router.currentRoute.value.path).toBe('/library/1');
    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain('Open Full Details');
    wrapper.unmount();
  });
});
