declare module 'coxswain:preview/types@0.2.0' {
  /**
   * A file Coxswain opened for the plugin, read-only: 0 is the file handed in, 1 and up its
   * companion files in the order the manifest names them, then any file the user picked for
   * the session (`next::pick-file`). The plugin never sees a path.
   */
  export type File = number;
  /**
   * Which app asks.
   * # Variants
   * 
   * ## `"terminal"`
   * 
   * ## `"desktop"`
   */
  export type App = "terminal" | "desktop";
  /**
   * The two kinds of view (decision 4). The manifest names the kinds a plugin gives; the app
   * offers the kinds it draws, and the plugin answers with the richest it supports.
   * # Variants
   * 
   * ## `"blocks"`
   * 
   * Building blocks Coxswain draws, in both apps.
   * ## `"web"`
   * 
   * A sealed web view: the plugin's own HTML, JavaScript and CSS in a frame with no network,
   * no Coxswain API, and no files but the ones Coxswain serves it read-only. Desktop app only.
   */
  export type Kind = "blocks" | "web";
  /**
   * What the app offers when it opens a session.
   */
  export interface Offer {
    app: App,
    /**
     * The kinds this app draws, richest first: the desktop app [web, blocks], the terminal
     * app [blocks]. At most 2.
     */
    kinds: Array<Kind>,
    /**
     * The user's language, as a BCP 47 tag ("da", "de-CH"), for the plugin's own labels.
     */
    language: string,
    /**
     * The preview's size when it opens, in cells (terminal) or CSS pixels (desktop). A hint:
     * Coxswain lays the blocks out and fetches what fits.
     */
    width: number,
    height: number,
  }
  /**
   * A range of items a large block numbers itself (lines, rows, pages, steps, bytes), from
   * `start` up to, not including, `end`. `start` <= `end`.
   */
  export interface Range {
    start: bigint,
    end: bigint,
  }
  /**
   * How many there are: an exact count, or at least this many while the plugin is still
   * counting (a log being followed, a large file on its first pass). A count that only grows
   * keeps its block's revision, so what Coxswain fetched stays.
   */
  export type Count = CountExact | CountAtLeast;
  export interface CountExact {
    tag: 'exact',
    val: bigint,
  }
  export interface CountAtLeast {
    tag: 'at-least',
    val: bigint,
  }
  /**
   * A named role a span of text is drawn in; each app maps it to the user's theme. The names
   * are a versioned part of this contract.
   * # Variants
   * 
   * ## `"plain"`
   * 
   * ## `"heading"`
   * 
   * ## `"dim"`
   * 
   * ## `"strong"`
   * 
   * ## `"emphasis"`
   * 
   * ## `"code"`
   * 
   * ## `"link"`
   * 
   * ## `"keyword"`
   * 
   * ## `"string"`
   * 
   * ## `"number"`
   * 
   * ## `"comment"`
   * 
   * ## `"added"`
   * 
   * ## `"removed"`
   * 
   * ## `"changed"`
   * 
   * ## `"match"`
   * 
   * ## `"warning"`
   * 
   * ## `"error"`
   */
  export type Role = "plain" | "heading" | "dim" | "strong" | "emphasis" | "code" | "link" | "keyword" | "string" | "number" | "comment" | "added" | "removed" | "changed" | "match" | "warning" | "error";
  /**
   * A run of text in one role. Text at most 64 KiB.
   */
  export interface Span {
    text: string,
    role: Role,
    /**
     * For role `link`: where it goes. An `https:` or `http:` address opens in the user's
     * browser after Coxswain shows it and the user agrees; anything else is sent back as
     * `follow`. At most 2 KiB; none for other roles. Coxswain shows the whole address, with
     * the plugin's name, before it opens one.
     */
    link?: string,
  }
  /**
   * One line of text: its spans in order, at most 4,096 of them and 1 MiB in all (64 KiB in a
   * table cell).
   */
  export type Line = Array<Span>;
  /**
   * A name and its value: a header field, a property. Value at most 64 KiB.
   */
  export interface Field {
    name: string,
    value: string,
    /**
     * The role the value is drawn in: `plain` for most; an expired date in `error`.
     */
    role: Role,
  }
  /**
   * A thing the user can pick in a view, named by the block it is in. Picking is the general
   * form of "click this": a row, a tree node, a cell, a page, a step, a region of a picture.
   */
  export type Target = TargetRow | TargetNode | TargetCell | TargetItem | TargetRegion | TargetSpan;
  /**
   * A row of a table block, or a line of a text block.
   */
  export interface TargetRow {
    tag: 'row',
    val: bigint,
  }
  /**
   * A node of a tree block, by the id the plugin gave it.
   */
  export interface TargetNode {
    tag: 'node',
    val: bigint,
  }
  /**
   * A cell (or point) of a grid block: column, then row, from the top left.
   */
  export interface TargetCell {
    tag: 'cell',
    val: [number, number],
  }
  /**
   * A page of a pager block, or a step of a timeline block.
   */
  export interface TargetItem {
    tag: 'item',
    val: bigint,
  }
  /**
   * A region of a picture block, by its index in `regions`.
   */
  export interface TargetRegion {
    tag: 'region',
    val: number,
  }
  /**
   * A span of a fetched text line: the line's row, then the span's index in the line. Only
   * spans the chunk marks `pickable` are picked (a log's column value, a fold's marker).
   */
  export interface TargetSpan {
    tag: 'span',
    val: [bigint, number],
  }
  /**
   * How a thing is marked; each app draws each mark its own way (a tint, a frame, a dot).
   */
  export interface Marks {
    /**
     * Picked: the thing the user acts on (a piece, a record, a node).
     */
    selected?: boolean,
    /**
     * Where a pick can go next (a legal square; a folder a file can move to; a record a value
     * can be copied into).
     */
    target?: boolean,
    /**
     * What changed last (the last move; the row just edited).
     */
    last?: boolean,
    /**
     * Needs attention (a king in check; a row that does not parse).
     */
    alert?: boolean,
    /**
     * A search hit.
     */
    hit?: boolean,
    /**
     * Can be picked at all; things without it ignore a pick.
     */
    pickable?: boolean,
  }
  /**
   * A thing and its marks, for marks on things fetched by range.
   */
  export interface Marked {
    target: Target,
    marks: Marks,
  }
  /**
   * ---------------------------------------------------------------------------------------
   * The building blocks. A view is a flat list of blocks; containers (tabs, split) name their
   * children by index in that list, always a later index, so a view is a tree with no cycles.
   * Small blocks come whole. Large ones (text, bytes, table, tree, pager, timeline, a tiled
   * picture) come as a size and an id; Coxswain fetches what is on screen with `fetch`.
   * ---------------------------------------------------------------------------------------
   * Text by lines, fetched by range. Coxswain highlights it with its own grammars when
   * `language` is set ("rust", "json"); otherwise it is drawn in the plugin's roles. Folding
   * (a stack trace, a section) is the plugin's: a button, or a pickable marker span, and the
   * rows under a new revision, each keeping its own number (`chunk.numbers`).
   */
  export interface TextBlock {
    lines: Count,
    language: string,
    wrap: boolean,
    /**
     * A line drawn above the lines, scrolled sideways with them: column names.
     */
    header?: string,
  }
  /**
   * Bytes of a file, drawn by Coxswain as hex and characters; Coxswain reads them itself.
   */
  export interface BytesBlock {
    file: File,
    range: Range,
  }
  /**
   * A table: columns now, rows by range. Sorting and filtering are events (`sort`, `query`),
   * answered with the same block id and a new revision, so a million rows are never sent.
   */
  export interface TableBlock {
    columns: Array<string>,
    rows: Count,
    /**
     * The column sorted by, and whether descending; none when in file order.
     */
    sorted?: [number, boolean],
    /**
     * Some when the user may type a query that filters the rows (the plugin decides what it
     * matches): the query now, empty for none, which the query box shows.
     */
    query?: string,
  }
  /**
   * A tree, or a list (a tree of one level), with columns beside the labels. Children are
   * fetched by parent and range, so a folder of a million entries in an archive opens at once.
   * Sorting by a column is the `sort` event, as for a table.
   */
  export interface TreeBlock {
    /**
     * Names of the columns after the label (size, date); at most 16.
     */
    columns: Array<string>,
    roots: Count,
    sorted?: [number, boolean],
  }
  /**
   * Where a picture's pixels come from.
   */
  export type PictureSource = PictureSourceTiles | PictureSourceFile;
  /**
   * Tiles the plugin makes, each a picture: None, one picture fetched as tile (0, 0, 0);
   * Some(n), tiles of n x n pixels at levels 0 (full size) up, each half the last, fetched as
   * Coxswain zooms and pans. A tile is a PNG, told by its signature; at most 32 MiB, 16,384
   * pixels a side, 64 megapixels.
   */
  export interface PictureSourceTiles {
    tag: 'tiles',
    val: number | undefined,
  }
  /**
   * A range of a file handed in, which Coxswain decodes itself as it does an image today
   * (JPEG, PNG, WebP, GIF with its animation, AVIF), or SVG (`image/svg+xml`), which Coxswain
   * draws at the block's size (at most 4,096 pixels a side) in a process of its own with a
   * memory cap and a 2-second limit, without fonts (text is not drawn) and without reading
   * anything the SVG names; at most 8 MiB. An app that cannot decode a type (the terminal app
   * and AVIF) shows the alt text.
   */
  export interface PictureSourceFile {
    tag: 'file',
    val: [File, Range, string],
  }
  /**
   * A part of a picture: a rectangle in full-size pixels and its tooltip.
   */
  export interface Region {
    x: number,
    y: number,
    width: number,
    height: number,
    tip: string,
  }
  /**
   * A picture.
   */
  export interface PictureBlock {
    width: number,
    height: number,
    source: PictureSource,
    /**
     * What it shows, for a reader, and for the terminal when it can draw no picture. At most
     * 4 KiB.
     */
    alt: string,
    /**
     * Parts the user can point at or pick; at most 4,096.
     */
    regions: Array<Region>,
  }
  /**
   * A pager: numbered pages, one shown at a time (a PDF's pages, slides, a comic). Each page
   * is fetched as a view of its own, whose blocks may not hold another pager; block ids are
   * unique in the whole session, pages included.
   */
  export interface PagerBlock {
    pages: Count,
    current: bigint,
  }
  /**
   * A timeline: numbered steps with labels, one current (a game's moves, a log's events, a
   * file's versions). Labels are fetched by range; picking a step is an event.
   */
  export interface TimelineBlock {
    steps: Count,
    current: bigint,
  }
  /**
   * Whether a grid's things sit in its cells (chess, draughts, a calendar) or on the points
   * where its lines cross (Go, xiangqi).
   * # Variants
   * 
   * ## `"cells"`
   * 
   * ## `"points"`
   */
  export type GridOn = "cells" | "points";
  /**
   * What a grid's arrow keys do while it has the focus: move a cell cursor that enter picks
   * (cursor), or walk the session's line as a game's board does (step: left and right
   * `step.by(-1)` and `by(1)`, home and end `first` and `last`, up and down `aside(-1)` and
   * `aside(1)`, enter picks `item(0)`, the position shown; no cursor drawn, a click still
   * picks a cell).
   * # Variants
   * 
   * ## `"cursor"`
   * 
   * ## `"step"`
   */
  export type GridKeys = "cursor" | "step";
  /**
   * One cell of a grid.
   */
  export interface Cell {
    /**
     * What it holds, named `family:code`. A family an app knows is drawn in that app's own art
     * and the theme's colours (`chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`, `draughts:wK`);
     * `text:` draws its code as text (`text:17`, a day of a month); any other family draws its
     * code as text too. Empty when the cell is empty. At most 32 bytes.
     */
    symbol: string,
    marks: Marks,
  }
  /**
   * A grid: a board, a calendar, a puzzle, a seating plan. Sent whole: at most 64 x 64.
   */
  export interface GridBlock {
    on: GridOn,
    keys: GridKeys,
    columns: number,
    rows: number,
    /**
     * Row by row from the top left, `columns` x `rows` of them.
     */
    cells: Array<Cell>,
    /**
     * Labels along the edges ("a".."h"; "Mon".."Sun"), or empty: `columns` and `rows` long.
     */
    columnLabels: Array<string>,
    rowLabels: Array<string>,
    /**
     * Arrows from one cell to another (a plan, a link between two records); at most 64.
     */
    arrows: Array<[[number, number], [number, number]]>,
  }
  export interface Button {
    /**
     * The plugin's own id, sent back in `press`.
     */
    id: string,
    label: string,
    /**
     * A key the plugin suggests ("n", "ctrl+right"); used only when it is free in the
     * preview, and then shown beside the label and in F1's "This preview" part. May be empty.
     * Never Ctrl+S, which saves a proposed change: the call fails.
     */
    key: string,
    enabled: boolean,
    /**
     * Non-empty: Coxswain asks the user for a line of text first, with this prompt (go to a
     * page, a new value), and sends it with the press.
     */
    prompt: string,
    /**
     * The line the prompt starts with: the value now, to change. May be empty.
     */
    value: string,
    /**
     * What the button does, in a sentence: the desktop app's tooltip (the terminal app shows
     * the label only). May be empty.
     */
    tip: string,
  }
  /**
   * Buttons: actions the user can take. Each is pressed by a click, by its key, from the
   * action menu (Shift+F10) or from F9's command list, while the preview has the focus;
   * Coxswain puts the plugin's name before its labels there, so they cannot pass for its own.
   */
  export interface ButtonsBlock {
    buttons: Array<Button>,
  }
  /**
   * A choice: one of several options (a variation to follow, a sheet, a log level).
   */
  export interface ChoiceBlock {
    id: string,
    label: string,
    options: Array<string>,
    chosen: number,
  }
  /**
   * Something the app's own viewer or player shows from a range of a file, which Coxswain
   * feeds by range: sound, video, a PDF, a font's sample. The media type must be one Coxswain
   * allows (audio/*, video/*, application/pdf, font/*). Desktop app; the terminal app shows
   * `alt` (at most 4 KiB). Sound and video are not
   * played yet: the desktop app plays only its own previews' files, and says so in their place.
   */
  export interface MediaBlock {
    file: File,
    range: Range,
    mime: string,
    alt: string,
  }
  export interface TabsBlock {
    labels: Array<string>,
    children: Uint32Array,
    shown: number,
  }
  /**
   * Blocks side by side (`across`) or one above another, with their shares of the space; a
   * share of 0 is as much room as the block draws in (a row of buttons or a choice).
   */
  export interface SplitBlock {
    across: boolean,
    /**
     * At most 8.
     */
    children: Uint32Array,
    /**
     * Shares in percent, one per child, adding up to 100.
     */
    shares: Uint8Array,
  }
  /**
   * The sealed web view (kind `web` only).
   */
  export interface WebBlock {
    /**
     * The entry page, a relative path inside the package's `web/` folder: no `..`, no link
     * out of it.
     */
    entry: string,
    /**
     * Ranges of the files handed in that the frame may read, served read-only at addresses of
     * this session only, by their index in this list (`serves/0`, `serves/1`, …), with range
     * requests. At most 64.
     */
    serves: Array<[File, Range]>,
  }
  /**
   * One block of a view.
   */
  export type Block = BlockNote | BlockFields | BlockText | BlockBytes | BlockTable | BlockTree | BlockPicture | BlockPager | BlockTimeline | BlockGrid | BlockButtons | BlockChoice | BlockMedia | BlockTabs | BlockSplit | BlockWeb;
  /**
   * A short text, sent whole: at most 64 KiB, as lines.
   */
  export interface BlockNote {
    tag: 'note',
    val: Array<Line>,
  }
  /**
   * Name and value pairs, sent whole.
   */
  export interface BlockFields {
    tag: 'fields',
    val: Array<Field>,
  }
  export interface BlockText {
    tag: 'text',
    val: TextBlock,
  }
  export interface BlockBytes {
    tag: 'bytes',
    val: BytesBlock,
  }
  export interface BlockTable {
    tag: 'table',
    val: TableBlock,
  }
  export interface BlockTree {
    tag: 'tree',
    val: TreeBlock,
  }
  export interface BlockPicture {
    tag: 'picture',
    val: PictureBlock,
  }
  export interface BlockPager {
    tag: 'pager',
    val: PagerBlock,
  }
  export interface BlockTimeline {
    tag: 'timeline',
    val: TimelineBlock,
  }
  export interface BlockGrid {
    tag: 'grid',
    val: GridBlock,
  }
  export interface BlockButtons {
    tag: 'buttons',
    val: ButtonsBlock,
  }
  export interface BlockChoice {
    tag: 'choice',
    val: ChoiceBlock,
  }
  export interface BlockMedia {
    tag: 'media',
    val: MediaBlock,
  }
  export interface BlockTabs {
    tag: 'tabs',
    val: TabsBlock,
  }
  export interface BlockSplit {
    tag: 'split',
    val: SplitBlock,
  }
  export interface BlockWeb {
    tag: 'web',
    val: WebBlock,
  }
  /**
   * A block in a view, with the id fetches and events name it by. When a large block's content
   * changes other than by growing (sorted, filtered, another game), its revision changes, and
   * Coxswain drops what it fetched for it; with the same id and revision it keeps its fetched
   * ranges across views, so a step on a board does not fetch the game list again.
   */
  export interface Placed {
    id: number,
    revision: number,
    block: Block,
  }
  /**
   * A question the view asks before the event it came from is done: which promotion piece;
   * which of two records to keep; overwrite or rename. Coxswain shows it at the thing picked (a
   * menu at it in the desktop app, a dialog in the terminal app) and sends `answer`: an option,
   * or none when the user pressed Esc, and the plugin answers with the view before the pick.
   */
  export interface Ask {
    question: string,
    /**
     * An option may name a symbol (`chess:wQ`), drawn as it is in a grid.
     */
    options: Array<string>,
  }
  /**
   * What the user sees. At most 256 blocks; block 0 is the root.
   */
  export interface View {
    /**
     * At most 256 bytes.
     */
    title: string,
    blocks: Array<Placed>,
    /**
     * The thing focused when the view opens, and its block.
     */
    focus?: [number, Target],
    /**
     * Work still going on that changes this view by itself (a list still filling, a page
     * still being made, checks against the disk). While it is true, Coxswain sends `tick`
     * about four times a second; ticks do not count as use for the idle time.
     */
    busy: boolean,
    /**
     * A question to answer before anything else.
     */
    ask?: Ask,
    /**
     * A line for the status bar. May be empty.
     */
    status: string,
    /**
     * What the plugin needs to come back to this view in a new session (the page, the game,
     * the step), at most 64 KiB, handed to `open` when Coxswain reopens a session it stopped.
     */
    state: Uint8Array,
  }
  /**
   * ---------------------------------------------------------------------------------------
   * Fetching what is on screen.
   * ---------------------------------------------------------------------------------------
   * What Coxswain asks for.
   */
  export type Want = WantLines | WantRows | WantChildren | WantTile | WantPage | WantHits;
  /**
   * Lines of a text block, or step labels of a timeline. At most 10,000 a call.
   */
  export interface WantLines {
    tag: 'lines',
    val: Range,
  }
  /**
   * Rows of a table block. At most 1,000 a call.
   */
  export interface WantRows {
    tag: 'rows',
    val: Range,
  }
  /**
   * Children of a tree node (none: the roots), by range. At most 1,000 a call.
   */
  export interface WantChildren {
    tag: 'children',
    val: [bigint | undefined, Range],
  }
  /**
   * One tile of a picture block: level, column, row.
   */
  export interface WantTile {
    tag: 'tile',
    val: [number, number, number],
  }
  /**
   * One page of a pager block, as a view of its own.
   */
  export interface WantPage {
    tag: 'page',
    val: bigint,
  }
  /**
   * The numbers of the rows or lines that match the block's query, in a range of them: for
   * next and previous hit beyond what is fetched. At most 10,000 a call.
   */
  export interface WantHits {
    tag: 'hits',
    val: Range,
  }
  /**
   * A node of a tree.
   */
  export interface Node {
    /**
     * The plugin's own id, unique in the tree; children are fetched by it.
     */
    id: bigint,
    label: Line,
    /**
     * One value per column of the tree block.
     */
    cells: Array<string>,
    /**
     * How many children it has; zero for a leaf.
     */
    children: Count,
  }
  /**
   * What a fetch answers.
   */
  export type Got = GotLines | GotRows | GotNodes | GotTile | GotPage | GotHits;
  export interface GotLines {
    tag: 'lines',
    val: Array<Line>,
  }
  export interface GotRows {
    tag: 'rows',
    val: Array<Array<Line>>,
  }
  export interface GotNodes {
    tag: 'nodes',
    val: Array<Node>,
  }
  export interface GotTile {
    tag: 'tile',
    val: Uint8Array,
  }
  export interface GotPage {
    tag: 'page',
    val: View,
  }
  export interface GotHits {
    tag: 'hits',
    val: BigUint64Array,
  }
  /**
   * A fetch's answer with the marks on the things it holds (search hits, the selected row); at
   * most 10,000 marks.
   */
  export interface Chunk {
    got: Got,
    marks: Array<Marked>,
    /**
     * For lines got: each line's own number, from 1, one per line (a file's line under a
     * filter); empty when the lines are numbered by their rows.
     */
    numbers: BigUint64Array,
  }
  /**
   * ---------------------------------------------------------------------------------------
   * Events: the user did something; the plugin answers with the next view.
   * ---------------------------------------------------------------------------------------
   */
  export type Step = StepBy | StepFirst | StepLast | StepAside;
  export interface StepBy {
    tag: 'by',
    val: bigint,
  }
  export interface StepFirst {
    tag: 'first',
  }
  export interface StepLast {
    tag: 'last',
  }
  /**
   * Sideways, to another line at the same place (another variation); negative is up.
   */
  export interface StepAside {
    tag: 'aside',
    val: bigint,
  }
  export type Event = EventPick | EventPress | EventChoose | EventAnswer | EventStep | EventSort | EventQuery | EventFollow | EventPicked | EventTick | EventMessage;
  /**
   * The user picked a thing: clicked it, or pressed Enter on it.
   */
  export interface EventPick {
    tag: 'pick',
    val: [number, Target],
  }
  /**
   * The user pressed a button, by its id, with the line typed for a button with a prompt.
   */
  export interface EventPress {
    tag: 'press',
    val: [string, string | undefined],
  }
  /**
   * The user chose an option of a choice block.
   */
  export interface EventChoose {
    tag: 'choose',
    val: [string, number],
  }
  /**
   * The answer to the view's question: an option, or none for Esc.
   */
  export interface EventAnswer {
    tag: 'answer',
    val: number | undefined,
  }
  /**
   * The user stepped in a timeline or pager block: by a count (negative is back), or to its
   * first or last item.
   */
  export interface EventStep {
    tag: 'step',
    val: [number, Step],
  }
  /**
   * The user sorted a table or tree block by a column.
   */
  export interface EventSort {
    tag: 'sort',
    val: [number, number, boolean],
  }
  /**
   * The user typed a query in a table or text block, or in the preview's own search (none).
   */
  export interface EventQuery {
    tag: 'query',
    val: [number | undefined, string],
  }
  /**
   * The user followed a link that is no web address.
   */
  export interface EventFollow {
    tag: 'follow',
    val: string,
  }
  /**
   * The user picked the file asked for by `next::pick-file`, by its new number; none when
   * the user cancelled.
   */
  export interface EventPicked {
    tag: 'picked',
    val: File | undefined,
  }
  /**
   * The view said it is busy, and a quarter of a second has passed.
   */
  export interface EventTick {
    tag: 'tick',
  }
  /**
   * The sealed web view sent a message, at most 1 MiB.
   */
  export interface EventMessage {
    tag: 'message',
    val: string,
  }
  /**
   * A change to file 0 the plugin proposes (decision 7). The new bytes are fetched with
   * `proposed`, at most 1 MiB a call; their length is at most 64 MiB or four times the file's
   * size, whichever is more, and the disk must have room for it.
   */
  export type Change = ChangeNewFile | ChangeAppend | ChangeSplice | ChangeWhole;
  /**
   * A new file beside file 0, by its name: a saved line, an export. A name with a separator,
   * `..` or nothing in it is refused; a name already taken gets a free one (`name (2).pgn`),
   * so nothing is overwritten.
   */
  export interface ChangeNewFile {
    tag: 'new-file',
    val: [string, bigint],
  }
  /**
   * Bytes added at the end of file 0.
   */
  export interface ChangeAppend {
    tag: 'append',
    val: bigint,
  }
  /**
   * A range of file 0 replaced by this many new bytes.
   */
  export interface ChangeSplice {
    tag: 'splice',
    val: [Range, bigint],
  }
  /**
   * File 0's whole new content.
   */
  export interface ChangeWhole {
    tag: 'whole',
    val: bigint,
  }
  export interface Proposal {
    /**
     * One line saying what changes, shown with the plugin's name.
     */
    summary: string,
    change: Change,
  }
  /**
   * The answer to an event.
   */
  export type Next = NextView | NextSame | NextPropose | NextPickFile | NextReply | NextSwitch;
  /**
   * A new view.
   */
  export interface NextView {
    tag: 'view',
    val: View,
  }
  /**
   * Nothing changed (a pick on a thing that cannot be picked).
   */
  export interface NextSame {
    tag: 'same',
  }
  /**
   * A change to a file, which Coxswain shows, asks about, saves and puts in Undo. Only from
   * a plugin whose manifest says `edits = true`; refused for a file inside an archive or one
   * the user cannot write.
   */
  export interface NextPropose {
    tag: 'propose',
    val: Proposal,
  }
  /**
   * Ask the user to pick another file for this session (a second BOM to compare with), with
   * this prompt; the file comes as `picked`.
   */
  export interface NextPickFile {
    tag: 'pick-file',
    val: string,
  }
  /**
   * For the sealed web view: a message to its frame, at most 1 MiB.
   */
  export interface NextReply {
    tag: 'reply',
    val: string,
  }
  /**
   * A new view of the other kind the app offered (`web` to blocks, or back); Coxswain then
   * asks for it with `switching::switched` and draws the new kind. Refused, the view kept, for
   * the kind shown, a kind not in the offer or the manifest, or from a plugin that does not
   * export `switching`. Switch only to a kind the offer holds.
   */
  export interface NextSwitch {
    tag: 'switch',
    val: Kind,
  }
  /**
   * A short message for the user, at most 1 KiB.
   */
  export type Error = string;
}
