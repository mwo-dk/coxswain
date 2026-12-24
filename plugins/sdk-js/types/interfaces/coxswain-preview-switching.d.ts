/// <reference path="./coxswain-preview-preview.d.ts" />
/// <reference path="./coxswain-preview-types.d.ts" />
declare module 'coxswain:preview/switching@0.2.0' {
  /**
   * The first view of `kind`, asked for right after the session answered `switch(kind)`; it is
   * checked like any view, as one of that kind.
   *
   * @throws {Error} To return the error of the result, throw it, or an `Error` that has it as its `payload`.
   */
  export function switched(session: Session, kind: Kind): View;
  export type Kind = import('coxswain:preview/types@0.2.0').Kind;
  export type View = import('coxswain:preview/types@0.2.0').View;
  export type Error = import('coxswain:preview/types@0.2.0').Error;
  export type Session = import('coxswain:preview/preview@0.2.0').Session;
}
