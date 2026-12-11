import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushPromises, mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { createMemoryHistory, createRouter } from 'vue-router';
import { i18n } from '@/i18n';
import DiscoverView from '@/views/discover/DiscoverView.vue';
import CollectionsView from '@/views/collections/CollectionsView.vue';
import CalendarView from '@/views/calendar/CalendarView.vue';
import { useAuthStore } from '@/stores/auth';

vi.mock('@/api/dashboard', () => ({
  getDiscoverShelves: vi.fn().mockImplementation(({ shelf }: { shelf?: string }) =>
    Promise.resolve(
      shelf === 'trending'
        ? [
            {
              tmdb_id: 999,
              title: 'Blade Runner 2049',
              media_type: 'movies',
              popularity: 120,
              release_date: '2017-10-06',
              poster_url: null,
              backdrop_url: null,
              overview: 'A young blade runner discovers a secret.',
              in_library: false,
              media_item_id: null,
            },
          ]
        : [],
    ),
  ),
  getCalendar: vi.fn().mockResolvedValue([
    {
      date: '2026-12-12',
      event_kind: 'episode',
      title: 'Andor',
      season_number: 2,
      episode_number: 3,
      episode_title: 'Harvest',
      media_item_id: '55',
      version_target_id: '550',
      library_id: '2',
      media_type: 'series',
      monitored: true,
      has_file: false,
      poster_url: null,
    },
  ]),
  calendarFeedUrl: vi.fn().mockReturnValue('/api/v1/calendar/feed.ics'),
}));

vi.mock('@/api/media', () => ({
  listCollections: vi.fn().mockResolvedValue({
    items: [
      {
        id: '7',
        tmdb_id: 10,
        title: 'Dune Collection',
        monitored: true,
        available_count: 1,
        part_count: 2,
        minimum_availability: 'released',
        search_on_add: false,
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
      },
    ],
    total: 1,
    page: 1,
    page_size: 24,
    has_more: false,
  }),
  getCollection: vi.fn().mockResolvedValue({
    summary: {
      id: '7',
      tmdb_id: 10,
      title: 'Dune Collection',
      monitored: true,
      available_count: 1,
      part_count: 2,
      minimum_availability: 'released',
      search_on_add: false,
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    },
    parts: [
      { tmdb_movie_id: 438631, title: 'Dune', year: 2021, media_item_id: '42', poster_url: null },
      { tmdb_movie_id: 693134, title: 'Dune: Part Two', year: 2024, media_item_id: null, poster_url: null },
    ],
  }),
  updateCollection: vi.fn(),
  lookupMedia: vi.fn().mockResolvedValue([]),
  upsertMovie: vi.fn(),
  upsertSeries: vi.fn(),
}));

vi.mock('@/api/quality', () => ({
  listQualityProfiles: vi.fn().mockResolvedValue([]),
}));

vi.mock('@/api/libraries', () => ({
  listLibraries: vi.fn().mockResolvedValue([]),
  listVirtualLibraries: vi.fn().mockResolvedValue([]),
}));

vi.mock('@/api/settings', () => ({
  getMetadataSettings: vi.fn().mockResolvedValue({ has_tmdb_api_key: true }),
}));

function makeRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/discover', component: DiscoverView },
      { path: '/collections', component: CollectionsView },
      { path: '/calendar', component: CalendarView },
      { path: '/media/:id', component: { template: '<div />' } },
      { path: '/settings/metadata', component: { template: '<div />' } },
    ],
  });
}

function seedAdmin() {
  const auth = useAuthStore();
  auth.principal = {
    user_id: 'u1',
    username: 'admin',
    email: null,
    roles: ['Admin'],
    permissions: ['library.view', 'library.manage', 'calendar.view', 'system.settings'],
  };
}

describe('Discover, Collections & Calendar views', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    localStorage.clear();
  });

  it('renders DiscoverView shelves and opens AddMediaModal directly in add mode on card click', async () => {
    const mediaApi = await import('@/api/media');
    vi.mocked(mediaApi.lookupMedia).mockClear();

    const router = makeRouter();
    await router.push('/discover');
    await router.isReady();
    seedAdmin();

    const wrapper = mount(DiscoverView, {
      attachTo: document.body,
      global: { plugins: [i18n, router] },
    });
    await flushPromises();

    expect(wrapper.text()).toContain('Trending');
    expect(wrapper.text()).toContain('Blade Runner 2049');

    const posterCard = wrapper.findAll('article').find((el) => el.text().includes('Blade Runner 2049'));
    expect(posterCard).toBeDefined();
    await posterCard!.trigger('click');
    await flushPromises();

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain('Blade Runner 2049');
    expect(dialog?.textContent).toContain('2017');
    expect(dialog?.textContent).toContain('Add to Library');
    expect(dialog?.querySelector('input[placeholder*="Search by title"]')).toBeNull();
    expect(mediaApi.lookupMedia).not.toHaveBeenCalled();

    wrapper.unmount();
  });

  it('renders CollectionsView and expands collection parts rail', async () => {
    const router = makeRouter();
    await router.push('/collections');
    await router.isReady();
    seedAdmin();

    const wrapper = mount(CollectionsView, { global: { plugins: [i18n, router] } });
    await flushPromises();

    expect(wrapper.text()).toContain('Dune Collection');
    expect(wrapper.text()).toContain('1 / 2');

    const expandBtn = wrapper.findAll('button').find((b) => b.text().includes('Dune Collection'));
    await expandBtn!.trigger('click');
    await flushPromises();

    expect(wrapper.text()).toContain('Dune: Part Two');
  });

  it('renders CalendarView agenda events and switches to Month grid', async () => {
    const router = makeRouter();
    await router.push('/calendar');
    await router.isReady();
    seedAdmin();

    const wrapper = mount(CalendarView, { global: { plugins: [i18n, router] } });
    await flushPromises();

    expect(wrapper.text()).toContain('Andor');
    expect(wrapper.text()).toContain('S02E03');

    const monthBtn = wrapper.findAll('button').find((b) => b.text().trim() === 'month');
    await monthBtn!.trigger('click');
    await flushPromises();

    expect(wrapper.text()).toContain('Sun');
    expect(wrapper.text()).toContain('Sat');
  });
});
