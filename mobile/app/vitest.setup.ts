import "@testing-library/jest-dom/vitest";

// jsdom lacks matchMedia — stub the minimal interface settings.ts needs
if (!window.matchMedia) {
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    onchange: null,
    dispatchEvent: () => false,
  })) as never;
}

// jsdom lacks scrollTo on elements
if (!Element.prototype.scrollTo) {
  Element.prototype.scrollTo = () => undefined;
}
