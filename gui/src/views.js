// Each module's own view, in the bundle only when its module is in the build: a module left out
// (`COXSWAIN_MODULES_OUT`, vite.config.js) makes its `__MODULE_<ID>__` false, the import behind
// it is dropped, and its view here is null (the callers then show the file as any other).
export const BomView = __MODULE_BOM__ ? (await import("./BomView.svelte")).default : null;
export const ProvenanceView = __MODULE_PROVENANCE__ ? (await import("./ProvenanceView.svelte")).default : null;
export const ChessView = __MODULE_GAMES__ ? (await import("./ChessView.svelte")).default : null;
export const GoView = __MODULE_GAMES__ ? (await import("./GoView.svelte")).default : null;
export const NetronView = __MODULE_NEURAL_NETWORKS__ ? (await import("./NetronView.svelte")).default : null;
