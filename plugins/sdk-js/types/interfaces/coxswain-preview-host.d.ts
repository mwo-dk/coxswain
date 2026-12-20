/// <reference path="./coxswain-preview-types.d.ts" />
declare module 'coxswain:preview/host@0.2.0' {
  /**
   * The size of a file in bytes; none when the plugin was handed no such file.
   */
  export function size(file: File): bigint | undefined;
  /**
   * Up to `length` bytes of a file from `offset`: fewer at its end, none past it. `length` is
   * at most 1 MiB. Reading costs fuel by the bytes read.
   */
  export function read(file: File, offset: bigint, length: number): Uint8Array | undefined;
  export type File = import('coxswain:preview/types@0.2.0').File;
}
