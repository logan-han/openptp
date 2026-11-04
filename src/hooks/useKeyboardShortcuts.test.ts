import { describe, expect, it } from "vitest";

import { isTypingTarget } from "./useKeyboardShortcuts";

function el(html: string): HTMLElement {
  const host = document.createElement("div");
  host.innerHTML = html;
  return host.firstElementChild as HTMLElement;
}

describe("isTypingTarget", () => {
  it("treats text fields, selects, sliders and editable content as typing", () => {
    expect(isTypingTarget(el('<input type="text">'))).toBe(true);
    expect(isTypingTarget(el('<input type="number">'))).toBe(true);
    expect(isTypingTarget(el('<input type="range">'))).toBe(true);
    expect(isTypingTarget(el("<textarea></textarea>"))).toBe(true);
    expect(isTypingTarget(el("<select></select>"))).toBe(true);
    const editable = el("<div></div>");
    Object.defineProperty(editable, "isContentEditable", { value: true });
    expect(isTypingTarget(editable)).toBe(true);
  });

  it("lets shortcuts through from tiles, buttons and checkboxes", () => {
    expect(isTypingTarget(el('<div role="gridcell" tabindex="0"></div>'))).toBe(false);
    expect(isTypingTarget(el("<button>Copy</button>"))).toBe(false);
    expect(isTypingTarget(el('<input type="checkbox">'))).toBe(false);
    expect(isTypingTarget(null)).toBe(false);
  });
});
