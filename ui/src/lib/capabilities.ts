/** Capability chips shown on installed model rows in views/Library.tsx.
 *
 * Only verified catalog metadata produces a chip: `vision` is the group-level
 * boolean, `capabilities` is group-level display metadata, and `mtp` is a
 * per-variant bench verdict. `audio` is deliberately withheld until the
 * composer can attach audio (CATALOG_V2.md §7). */

import type { ModelSpec } from "./types";

export type LibraryCapability =
  | "vision"
  | "reasoning"
  | "toolUse"
  | "multilingual"
  | "mtp";

export const LIBRARY_CAPABILITY_LABEL_KEYS = {
  vision: "library.capability.vision",
  reasoning: "library.capability.reasoning",
  toolUse: "library.capability.toolUse",
  multilingual: "library.capability.multilingual",
  mtp: "library.capability.mtp",
} as const satisfies Record<LibraryCapability, string>;

const METADATA_CAPABILITIES: Record<string, LibraryCapability> = {
  reasoning: "reasoning",
  toolUse: "toolUse",
  multilingual: "multilingual",
};
const METADATA_ORDER: LibraryCapability[] = ["reasoning", "toolUse", "multilingual"];

/** Group-level capabilities shared by every variant of this model. MTP is
 * deliberately absent: it is a per-variant verdict and must only appear on
 * the quantization that was actually bench-verified. */
export function groupCapabilities(spec: ModelSpec): LibraryCapability[] {
  const out: LibraryCapability[] = [];
  if (spec.vision) out.push("vision");
  const present = new Set(
    [...(spec.capabilities ?? []), ...(spec.customMetadata?.userCapabilities ?? [])]
      .map((raw) => METADATA_CAPABILITIES[raw])
      .filter((capability): capability is LibraryCapability => Boolean(capability)),
  );
  for (const capability of METADATA_ORDER) {
    if (present.has(capability)) out.push(capability);
  }
  return out;
}

/** Everything a specific installed variant can truthfully claim, including
 * MTP when *this* variant was verified. */
export function variantCapabilities(spec: ModelSpec): LibraryCapability[] {
  const out = groupCapabilities(spec);
  if ((spec.mtp || spec.mtpCompanion) && !out.includes("mtp")) out.push("mtp");
  return out;
}
