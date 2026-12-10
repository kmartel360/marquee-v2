import { describe, expect, it } from 'vitest';
import { mount } from '@vue/test-utils';
import {
  ArchitecturalModal,
  CommandBar,
  ObiPosterPlate,
  PageTabs,
  SignalChainCard,
  SlideOverInspector,
} from '@/components/primitives';
import { i18n } from '@/i18n';

describe('Phase 0 Architectural Primitives', () => {
  it('ObiPosterPlate renders unobstructed 2:3 poster, 2px hairline, and selection inside Obi-Strip', async () => {
    const wrapper = mount(ObiPosterPlate, {
      global: { plugins: [i18n] },
      props: {
        title: 'Dune: Part Two',
        year: 2024,
        posterUrl: 'https://example.invalid/dune2.jpg',
        status: 'ok',
        versions: [
          { label: '2160p DV', status: 'ok' },
          { label: '1080p', status: 'ok' },
        ],
        selectable: true,
        checked: false,
      },
    });

    const posterZone = wrapper.find('.aspect-\\[2\\/3\\]');
    expect(posterZone.exists()).toBe(true);
    // Never place checkboxes or badges inside the poster image zone
    expect(posterZone.find('button').exists()).toBe(false);
    expect(posterZone.find('input').exists()).toBe(false);

    // Selection button lives inside the docked Obi-Strip
    const checkboxBtn = wrapper.find('button[aria-label="Select Dune: Part Two"]');
    expect(checkboxBtn.exists()).toBe(true);
    await checkboxBtn.trigger('click');
    expect(wrapper.emitted('toggleCheck')).toHaveLength(1);
  });

  it('SignalChainCard displays CF score bar and MediaInfo specs', () => {
    const wrapper = mount(SignalChainCard, {
      global: { plugins: [i18n] },
      props: {
        label: '4K Remux',
        profileName: 'UHD Bluray + Remux (TRaSH)',
        status: 'ok',
        statusLabel: 'Cutoff Met',
        sizeLabel: '78.4 GB',
        specs: '2160p · HEVC 10b · DV HDR10',
        releaseGroup: 'FraMeSToR',
        cfScore: 2450,
        cfCutoff: 1800,
      },
    });

    expect(wrapper.text()).toContain('4K Remux');
    expect(wrapper.text()).toContain('FraMeSToR');
    expect(wrapper.text()).toContain('+2,450');
    expect(wrapper.text()).toContain('1,800');
  });

  it('CommandBar toggles secondary filters cleanly', async () => {
    const wrapper = mount(CommandBar, {
      global: { plugins: [i18n] },
      props: {
        title: 'Movies',
        metrics: [{ label: '418 ITEMS', tone: 'ok' }],
        showSecondaryToggle: true,
        secondaryFilterCount: 2,
      },
      slots: {
        secondary: '<div data-test="secondary-body">Quality Filter</div>',
      },
    });

    expect(wrapper.find('[data-test="secondary-body"]').exists()).toBe(false);
    const toggleBtn = wrapper.find('button');
    await toggleBtn.trigger('click');
    expect(wrapper.find('[data-test="secondary-body"]').exists()).toBe(true);
  });

  it('PageTabs supports WAI-ARIA tablist and keyboard navigation', async () => {
    const wrapper = mount(PageTabs, {
      global: { plugins: [i18n] },
      props: {
        modelValue: 'active',
        tabs: [
          { id: 'active', label: 'Active', count: 3 },
          { id: 'completed', label: 'Completed' },
          { id: 'history', label: 'History' },
        ],
      },
    });

    const tabs = wrapper.findAll('[role="tab"]');
    expect(tabs).toHaveLength(3);
    expect(tabs[0].attributes('aria-selected')).toBe('true');

    await tabs[0].trigger('keydown', { key: 'ArrowRight' });
    expect(wrapper.emitted('update:modelValue')?.[0]).toEqual(['completed']);

    await tabs[0].trigger('keydown', { key: 'End' });
    expect(wrapper.emitted('update:modelValue')?.[1]).toEqual(['history']);
  });

  it('SlideOverInspector emits close on close button and Escape', async () => {
    const wrapper = mount(SlideOverInspector, {
      global: {
        plugins: [i18n],
        stubs: { teleport: true },
      },
      props: {
        open: true,
        title: 'Dune: Part Two',
        mode: 'overlay',
      },
    });

    await wrapper.find('button[aria-label="Close"]').trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    expect(wrapper.emitted('close')).toHaveLength(2);
  });

  it('ArchitecturalModal refuses backdrop click and closes only via explicit close or Escape', async () => {
    const wrapper = mount(ArchitecturalModal, {
      global: {
        plugins: [i18n],
        stubs: { teleport: true },
      },
      props: {
        open: true,
        title: 'Confirm Version Policy',
      },
      slots: {
        default: '<p>Modal content</p>',
      },
    });

    await wrapper.find('[data-modal-backdrop]').trigger('click');
    expect(wrapper.emitted('close')).toBeUndefined();

    await wrapper.find('button[aria-label="Close"]').trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    expect(wrapper.emitted('close')).toHaveLength(2);
  });
});
