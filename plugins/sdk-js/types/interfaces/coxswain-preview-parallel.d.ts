declare module 'coxswain:preview/parallel@0.2.0' {
  /**
   * File 0 cut into at most `parts` chunks for the manifest's `[[reads]]` entry `kind`: each
   * an offset and a length in bytes.
   *
   * @throws {string} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
   */
  export function split(kind: string, parts: number): Array<[bigint, bigint]>;
  /**
   * Text of the chunk at `offset`, `length` bytes long, from a cursor of the plugin's own (0 at
   * the chunk's start), at most 1 MiB: the text and the next cursor, none at the chunk's end.
   * An instance may be handed several chunks one after another, in no set order.
   *
   * @throws {string} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
   */
  export function work(kind: string, offset: bigint, length: bigint, cursor: bigint): [string, bigint | undefined];
}
