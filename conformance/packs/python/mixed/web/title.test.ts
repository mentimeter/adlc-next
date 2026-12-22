import { expect, test } from "vitest";
import { title } from "./title";

test("an empty title is Untitled", () => {
  expect(title("  ")).toBe("Untitled");
});
