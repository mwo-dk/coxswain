/// <reference path="./coxswain-preview-types.d.ts" />
declare module 'coxswain:preview/preview@0.2.0' {
  export type Offer = import('coxswain:preview/types@0.2.0').Offer;
  export type Kind = import('coxswain:preview/types@0.2.0').Kind;
  export type View = import('coxswain:preview/types@0.2.0').View;
  export type Event = import('coxswain:preview/types@0.2.0').Event;
  export type Next = import('coxswain:preview/types@0.2.0').Next;
  export type Want = import('coxswain:preview/types@0.2.0').Want;
  export type Chunk = import('coxswain:preview/types@0.2.0').Chunk;
  export type Error = import('coxswain:preview/types@0.2.0').Error;
  
  /**
  * One open preview (decision 6). It lives while the preview is open. Coxswain drops it when
  * the preview closes, after 5 minutes with no user input (a key, a click, a scroll; ticks do
  * not count), or when it passes a cap. The next input, a scroll's fetch included, opens a new
  * one with the last view's `state`, so the user comes back where they were; after a reopen
  * every block counts as a new revision, and the apps drop what they fetched.
  * 
  * Caps per call: fuel, a deadline, the answer's size. Per session: memory, at most 256 MiB;
  * fuel, a store of 100 calls' worth that each event the user makes (not a tick, not a
  * fetch) fills up again, so normal use never empties it and a plugin busy for ever on ticks
  * or fetches does. At most 4 preview sessions of one plugin at once; text sessions for Find and Ask
  * (`open-text`) are counted apart, at most one a search thread. A cap passed ends the session
  * with a message, and the preview says why.
  */
  export class Session {
    /**
     * This type does not have a public constructor.
     */
    private constructor();
    /**
    * Open file 0 for `offer`'s app. `kind` is the id of the manifest's `[[reads]]` entry it
    * matched; `state` is the last view's state when Coxswain reopens a session it stopped.
    * The answer is the kind of view chosen and the first view.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    static open(kind: string, offer: Offer, state: Uint8Array | undefined): [Session, Kind, View];
    /**
    * Text for Find and Ask only, with no view: the indexing helper's way in.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    static openText(kind: string): Session;
    /**
    * The next view after a user event.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    event(event: Event): Next;
    /**
    * Part of a large block: block id, the revision it was fetched for, what is wanted. A
    * stale revision fails the call; Coxswain fetches again with the new one.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    fetch(block: number, revision: number, want: Want): Chunk;
    /**
    * Text for Find and Ask from a cursor of the plugin's own (0 at the start), at most 1 MiB:
    * the text and the next cursor, none at the end. An empty text is no end.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    text(cursor: bigint): [string, bigint | undefined];
    /**
    * Bytes of the last proposal, by offset into its new bytes, at most 1 MiB a call.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    proposed(offset: bigint, length: number): Uint8Array;
    /**
    * What the user decided about the last proposal; the next view, or same.
    *
    * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
    */
    decided(saved: boolean): Next;
  }
}
