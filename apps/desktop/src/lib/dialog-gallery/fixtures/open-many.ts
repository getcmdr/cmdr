/** Fixtures for `open-many-files` (`#lib/file-explorer/pane/opening/OpenManyDialog.svelte`). Prop-driven. */
export interface OpenManyFixture {
  count: number
}

export const openManyFixtures: Record<string, OpenManyFixture | undefined> = {
  dozens: { count: 34 },
  most: { count: 1000 },
}
