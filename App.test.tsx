// SPDX-License-Identifier: Apache-2.0

// The Rust root tested from TypeScript: `nsh test` runs this file in a
// headless runner it builds with the crate, and `open(".")` starts the root
// (`nsh.json` "root").
import { expect, open, test } from "nsh/test";

test("shows the app in its own window", async () => {
  const app = await open(".");
  expect(app.texts()).toContain("MedioLoader Lite");
});
