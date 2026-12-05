# Editable solid history

Each solid already persists a neutral `Recipe` of ordered `FeatureNode` records. A node has a recipe-local ID and a `FeatureOp` with typed parameters and references to its input nodes. The B-Rep evaluator reconstructs the result from these records. Keep the recipe authoritative and treat Truck topology, tessellation and derived metrics as caches.

## Identity and dependencies

Address a feature by document identity, solid handle and node ID. Editing parameters preserves the node ID. Copying a solid creates a new handle with an independent recipe. When combining recipes, retain the target IDs and remap imported tool IDs and their references together. A timeline representation can use the recipe order while resolving dependencies by ID.

Validate that every ID is unique, every input refers to an earlier node, and the final node describes the requested result. Bound recipe size. Build a reverse index from inputs to consumers during validation. An edit invalidates the changed node and its transitive consumers. Reuse an intermediate result only when the node parameters and all inputs match, under the same kernel revision and evaluation settings. A cache miss evaluates the same recipe prefix as a fresh open.

The initial editing contract covers scalar and vector parameters of existing nodes. Persistent selection of a face or edge needs a separate design. Truck topology indices can change after regeneration, so they cannot serve as persisted identities for later face-based operations.

## Edit, regenerate and commit

The engine prepares a candidate recipe and snapshots the document instance, handle and revision. The worker evaluates the affected graph, prepares renderable geometry and reports the first failed feature, including its inputs and the kernel diagnostic. It does not own the drawing or Undo history.

The document thread applies a successful result as one undoable edit after checking that the document instance and target revision still match. Cancelled or stale work is discarded. Undo and Redo swap the committed recipe and its derived representation together. If a downstream operation fails, the drawing retains its previous valid geometry while the caller receives the rejected candidate and the feature that needs correction.

## Persistence and direct drafting

Retain the existing serialized recipe and node IDs in native documents. Rebuild derived representations when their revision or settings differ from the current evaluator. Keep imported geometry and existing 2D commands on their current paths. A direct solid command records the operation it already performs, and optional history editing exposes its existing parameters later.

Start with an engine command to edit one node and tests for selective invalidation, downstream failure, stale results, Undo/Redo and save/reopen. Add a graphical timeline once the engine contract can report dependencies and failed nodes consistently.
