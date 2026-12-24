import { describe, expect, it } from "vitest";
import i18n from "@/i18n";
import { resources } from "./locales";

/* Arabic has six plural forms. A form missing from the resources used to fall
   through to English in the middle of an Arabic screen. */

function flatten(node: object, prefix = ""): string[] {
  return Object.entries(node).flatMap(([key, child]) =>
    typeof child === "string" ? [prefix + key] : flatten(child as object, `${prefix}${key}.`),
  );
}

describe("Arabic plurals", () => {
  it("never fall back to English", async () => {
    await i18n.changeLanguage("ar");
    const bases = flatten(resources.en.translation)
      .filter((key) => key.endsWith("_other"))
      .map((key) => key.slice(0, -"_other".length));
    const english = bases.flatMap((key) =>
      [0, 1, 2, 3, 11, 100]
        .filter((count) => !/[\u0600-\u06ff]/.test(i18n.t(key, { count })))
        .map((count) => `${key} (${count})`),
    );
    await i18n.changeLanguage("en");
    expect(english).toEqual([]);
  });
});
