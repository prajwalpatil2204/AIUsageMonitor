import "@testing-library/jest-dom/vitest";

// jsdom does not implement matchMedia, which the theme hook uses.
if (!window.matchMedia) {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  (window as any).matchMedia = (query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  });
}

// jsdom does not implement ResizeObserver, which recharts' ResponsiveContainer
// requires. The stub never fires callbacks, so charts render with their last
// (zero) measured size — good enough to assert on surrounding content.
if (typeof (window as any).ResizeObserver === "undefined") {
  (window as any).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
