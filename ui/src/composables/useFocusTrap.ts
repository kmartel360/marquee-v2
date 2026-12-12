import { nextTick, onBeforeUnmount, watch, type Ref } from 'vue';

const FOCUSABLE_SELECTOR = [
  'a[href]',
  'area[href]',
  'button:not([disabled])',
  'input:not([disabled]):not([type="hidden"])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(', ');

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.hasAttribute('inert') && el.getAttribute('aria-hidden') !== 'true',
  );
}

/**
 * Traps keyboard Tab navigation inside a modal/drawer container while active
 * and restores focus to the trigger element when closed.
 */
export function useFocusTrap(
  containerRef: Ref<HTMLElement | null>,
  active: Ref<boolean>,
): void {
  let previouslyFocused: HTMLElement | null = null;
  let listenerAttached = false;

  function handleKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Tab' || !active.value) return;
    const container = containerRef.value;
    if (!container) return;

    const focusables = getFocusableElements(container);
    if (focusables.length === 0) {
      event.preventDefault();
      container.focus();
      return;
    }

    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    const current = document.activeElement as HTMLElement | null;
    const inside = current !== null && container.contains(current);

    if (event.shiftKey) {
      if (!inside || current === first) {
        event.preventDefault();
        last.focus();
      }
    } else if (!inside || current === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function attach(): void {
    if (typeof document === 'undefined' || listenerAttached) return;
    document.addEventListener('keydown', handleKeydown);
    listenerAttached = true;
  }

  function detach(): void {
    if (typeof document === 'undefined' || !listenerAttached) return;
    document.removeEventListener('keydown', handleKeydown);
    listenerAttached = false;
  }

  function restoreFocus(): void {
    const target = previouslyFocused;
    previouslyFocused = null;
    if (target && target.isConnected) {
      target.focus();
    }
  }

  watch(
    active,
    async (isActive, wasActive) => {
      if (typeof document === 'undefined') return;
      if (isActive) {
        if (!wasActive) {
          previouslyFocused =
            document.activeElement instanceof HTMLElement ? document.activeElement : null;
        }
        attach();
        await nextTick();
        if (!active.value) return;
        const container = containerRef.value;
        if (!container) return;
        const current = document.activeElement as HTMLElement | null;
        if (!current || !container.contains(current)) {
          const focusables = getFocusableElements(container);
          (focusables[0] ?? container).focus();
        }
      } else if (wasActive) {
        detach();
        restoreFocus();
      }
    },
    { immediate: true },
  );

  onBeforeUnmount(() => {
    detach();
    if (active.value) {
      restoreFocus();
    }
  });
}
