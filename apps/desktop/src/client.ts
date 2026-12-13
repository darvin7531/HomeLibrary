import { invoke } from '@tauri-apps/api/core';
export interface Book {edition_id:string;title:string;hash:string;bytes:number}
export interface Cursor {title:string;edition_id:string}
export interface Page {books:Book[];next_after:Cursor|null}
export interface Position {byte_offset:number;revision:number}
export interface OpenBook {text:string;position:Position}
export interface MediaItem {id:string;title:string;format:string;bytes:number;position_ms:number;audio:boolean}
export interface MediaPage {items:MediaItem[];next:string|null}
export interface ArchiveMember {index:number;name:string;folder:string;format:string;bytes:number;compressed_bytes:number;audio:boolean}
export interface ArchivePreview {token:string;title:string;members:ArchiveMember[];attachments:{name:string;kind:'image'|'description';bytes:number}[];ignored:number}
export interface ArchiveImport {title:string;books:Book[];media:MediaItem[];audio_folders:{folder:string;ids:string[]}[];failures:{filename:string;message:string}[];duplicates:number;ignored:number;archive_retained:boolean;retention_error:string|null;deferred_count:number}
export interface AudioImportBatch {items:MediaItem[];failures:{filename:string;message:string}[];duplicates:number;selected:number}
export interface Audiobook {id:string;title:string;chapters:MediaItem[];current:number;revision:number}
export interface AudiobookPage {items:Audiobook[];next:string|null}
export interface EmbeddedChapter {title:string;start_ms:number}
export interface EmbeddedChapters {kind:'nero'|'no_supported_chapters'|'unsupported_format';chapters:EmbeddedChapter[]}
export interface AudioGroup {id:string;current:number;revision:number;count:number}
export interface AudioStatus {id:string;title:string;position_ms:number;duration_ms:number|null;playing:boolean;ended:boolean;speed_percent:number;sleep_remaining_ms:number|null;group:AudioGroup|null}
export type AudioAction='play'|'pause'|'seek'|'status'|'speed'|'sleep';
export interface Chapter {title:string;byte_offset:number}
export interface OpenEbook extends OpenBook {chapters:Chapter[];activity:TxtActivity|null;activity_error:string|null}
export interface PdfPage {page:number;pages:number;revision:number;png:string;activity:TxtActivity|null;activity_error:string|null}
export type SeriesKind='media'|'txt'|'audiobook';
export interface CollectionMember {kind:SeriesKind;id:string}
export interface UserCollection {id:string;name:string;revision:number;members:CollectionMember[]}
export interface CatalogTags {tags:string[];revision:number}
export interface MediaSeries {series:string;volume:number|null;revision:number}
export interface Metadata {title:string;author:string;description:string;revision:number}
export interface LocalIdentity {library_id:string;profile_id:string;origin_id:string}
export interface PlatformCapabilities {android:boolean;audio:boolean;pdf:boolean;sharing:boolean}
export interface BackupReport {txt_books:number;files:number;bytes:number;unfinished_imports:number;quarantined_drafts:number;quarantined_producers:number}
export interface RestoreReport {report:BackupReport;library:string}
export interface BackupLibraries {current:string;next:string;available:string[]}
export interface HistoryScope {library:string;epoch:string;active:boolean}
export interface HistoryOp {origin:string;seq:string}
export interface HistoryCandidate {id:HistoryOp;session:string;offset:number;kind:'opened'|'active';conflicting_lineage:boolean}
export interface HistoryRun {start:HistoryOp;run:string;profile:string;kind:'initial'|'reread';edition:string;book:Book|null;byte_len:number;covered_bytes:number;coverage_events:number;opened_events:number;active_events:number;candidates:HistoryCandidate[];candidate_count:number;recommendation:'none'|'incomplete'|'auto'|'ambiguous';unpublished_draft:boolean}
export interface HistoryPage {active_scope:boolean;complete:boolean;runs:HistoryRun[];next:HistoryOp|null}
export interface ActivitySpan {start:number;end:number}
export interface TxtActivity {id:string;edition:string;opened_at:number;opened_offset:number;active_ms:number;revision:number;covered_bytes:number}
export interface ActivityCursor {opened_at:number;id:string}
export interface ActivityEntry {session:TxtActivity;book:Book;pass_no:number}
export interface ActivityPage {entries:ActivityEntry[];next:ActivityCursor|null}
export interface AudioActivityEntry {id:string;edition:string;title:string;group_id:string|null;group_title:string|null;opened_at:number;opened_offset:number;duration_ms:number;active_ms:number;covered_ms:number}
export interface AudioActivityPage {entries:AudioActivityEntry[];next:ActivityCursor|null}
export interface DocumentActivityEntry {session:TxtActivity;title:string;format:string;total:number;pass_no:number}
export interface DocumentActivityPage {entries:DocumentActivityEntry[];next:ActivityCursor|null}
export interface ClientPort {
  documentActivityPage(after:ActivityCursor|null):Promise<DocumentActivityPage>;
  recordEbookActivity(id:string,expectedRevision:number,activeMs:number,spans:ActivitySpan[]):Promise<TxtActivity>;
  recordPdfActivity(id:string,expectedRevision:number,activeMs:number,spans:ActivitySpan[]):Promise<TxtActivity>;
  audioActivityPage(after:ActivityCursor|null):Promise<AudioActivityPage>;
  activityStart(edition:string,openedOffset:number,expectedRevision:number,repeat?:boolean):Promise<TxtActivity>;
  restartEbookActivity(id:string,expectedRevision:number):Promise<TxtActivity>;
  restartPdfActivity(id:string,expectedRevision:number):Promise<TxtActivity>;
  activityRecord(id:string,expectedRevision:number,activeMs:number,spans:ActivitySpan[]):Promise<TxtActivity>;
  activityPage(after:ActivityCursor|null):Promise<ActivityPage>;
  historyScopes():Promise<HistoryScope[]>;
  historyPage(scope:HistoryScope,after:HistoryOp|null):Promise<HistoryPage>;
  backupExport():Promise<BackupReport|null>;
  backupRestore():Promise<RestoreReport|null>;
  backupLibraries():Promise<BackupLibraries>;
  backupSelectLibrary(name:string):Promise<void>;
  platformCapabilities():Promise<PlatformCapabilities>;
  collections():Promise<UserCollection[]>;
  createCollection(name:string):Promise<UserCollection>;
  renameCollection(id:string,name:string,expectedRevision:number):Promise<UserCollection>;
  setCollectionMember(id:string,member:CollectionMember,present:boolean,expectedRevision:number):Promise<UserCollection>;
  deleteCollection(id:string,expectedRevision:number):Promise<void>;
  catalogTags(kind:SeriesKind,id:string):Promise<CatalogTags>;
  saveCatalogTags(kind:SeriesKind,id:string,tags:CatalogTags):Promise<CatalogTags>;
  catalogSeries(kind:SeriesKind,id:string):Promise<MediaSeries>;
  saveCatalogSeries(kind:SeriesKind,id:string,series:MediaSeries):Promise<MediaSeries>;
  mediaSeries(id:string):Promise<MediaSeries>;
  saveMediaSeries(id:string,series:MediaSeries):Promise<MediaSeries>;
  mediaMetadata(id:string):Promise<Metadata>;
  saveMediaMetadata(id:string,metadata:Metadata):Promise<Metadata>;
  localIdentity():Promise<LocalIdentity>;
  openPdf(id:string):Promise<PdfPage>;
  pdfPage(id:string,page:number,expectedRevision:number):Promise<PdfPage>;
  closePdf(id:string):Promise<void>;
  openEbook(id:string):Promise<OpenEbook>;
  saveEbookPosition(id:string,byteOffset:number,expectedRevision:number):Promise<Position>;
  closeEbook(id:string):Promise<void>;
  media(after:string|null,query?:string):Promise<MediaPage>;
  importMedia():Promise<MediaItem|null>;
  importAudioBatch():Promise<AudioImportBatch|null>;
  previewZipArchive():Promise<ArchivePreview|null>;
  commitZipArchive(token:string,indices:number[],retain:boolean,archiveOnly:boolean):Promise<ArchiveImport>;
  cancelZipArchive(token:string):Promise<void>;
  audiobookCreate(title:string,chapters:string[]):Promise<Audiobook>;
  audiobookPage(after:string|null,query?:string):Promise<AudiobookPage>;
  audiobookGet(id:string):Promise<Audiobook>;
  audiobookSelect(id:string,current:number,expectedRevision:number):Promise<Audiobook>;
  audioOpen(id:string):Promise<AudioStatus>;
  audioOpenGroup(id:string,target?:number,expectedRevision?:number):Promise<AudioStatus>;
  audioCurrent():Promise<AudioStatus|null>;
  audioClose():Promise<void>;
  audioChapters(id:string):Promise<EmbeddedChapters>;
  audioControl(action:AudioAction,positionMs?:number,value?:number,expectedId?:string):Promise<AudioStatus>;
  catalog(after:Cursor|null,query?:string):Promise<Page>;
  importTxt():Promise<Book|null>;
  openTxt(editionId:string):Promise<OpenBook>;
  savePosition(editionId:string,byteOffset:number,expectedRevision:number):Promise<Position>;
}
export const client:ClientPort={
  documentActivityPage:after=>invoke('document_activity_page',{after}),
  recordEbookActivity:(id,expectedRevision,activeMs,spans)=>invoke('record_ebook_activity',{id,expectedRevision,activeMs,spans}),
  recordPdfActivity:(id,expectedRevision,activeMs,spans)=>invoke('record_pdf_activity',{id,expectedRevision,activeMs,spans}),
  audioActivityPage:after=>invoke('audio_activity_page',{after}),
  activityStart:(edition,openedOffset,expectedRevision,repeat=false)=>invoke('activity_start',{edition,openedOffset,expectedRevision,repeat}),
  restartEbookActivity:(id,expectedRevision)=>invoke('restart_ebook_activity',{id,expectedRevision}),
  restartPdfActivity:(id,expectedRevision)=>invoke('restart_pdf_activity',{id,expectedRevision}),
  activityRecord:(id,expectedRevision,activeMs,spans)=>invoke('activity_record',{id,expectedRevision,activeMs,spans}),
  activityPage:after=>invoke('activity_page',{after}),
  historyScopes:()=>invoke('history_scopes'),
  historyPage:(scope,after)=>invoke('history_page',{scope,after}),
  backupExport:()=>invoke('backup_export'),
  backupRestore:()=>invoke('backup_restore'),
  backupLibraries:()=>invoke('backup_libraries'),
  backupSelectLibrary:name=>invoke('backup_select_library',{name}),
  platformCapabilities:()=>invoke('platform_capabilities'),
  collections:()=>invoke('collections'),
  createCollection:name=>invoke('create_collection',{name}),
  renameCollection:(id,name,expectedRevision)=>invoke('rename_collection',{id,name,expectedRevision}),
  setCollectionMember:(id,member,present,expectedRevision)=>invoke('set_collection_member',{id,member,present,expectedRevision}),
  deleteCollection:(id,expectedRevision)=>invoke('delete_collection',{id,expectedRevision}),
  catalogTags:(kind,id)=>invoke('catalog_tags',{kind,id}),
  saveCatalogTags:(kind,id,tags)=>invoke('save_catalog_tags',{kind,id,tags}),
  catalogSeries:(kind,id)=>invoke('catalog_series',{kind,id}),
  saveCatalogSeries:(kind,id,series)=>invoke('save_catalog_series',{kind,id,series}),
  mediaSeries:id=>invoke('media_series',{id}),
  saveMediaSeries:(id,series)=>invoke('save_media_series',{id,series}),
  mediaMetadata:id=>invoke('media_metadata',{id}),
  saveMediaMetadata:(id,metadata)=>invoke('save_media_metadata',{id,metadata}),
  localIdentity:()=>invoke('local_identity'),
  openPdf:id=>invoke('open_pdf',{id}),
  pdfPage:(id,page,expectedRevision)=>invoke('pdf_page',{id,page,expectedRevision}),
  closePdf:id=>invoke('close_pdf',{id}),
  openEbook:id=>invoke('open_ebook',{id}),
  saveEbookPosition:(id,byteOffset,expectedRevision)=>invoke('save_ebook_position',{id,byteOffset,expectedRevision}),
  closeEbook:id=>invoke('close_ebook',{id}),
  media:(after,query)=>invoke('media_page',{after,query:query??null}),
  importMedia:()=>invoke('import_media'),
  importAudioBatch:()=>invoke('import_audio_batch'),
  previewZipArchive:()=>invoke('preview_zip_archive'),
  commitZipArchive:(token,indices,retain,archiveOnly)=>invoke('commit_zip_archive',{token,indices,retain,archiveOnly}),
  cancelZipArchive:token=>invoke('cancel_zip_archive',{token}),
  audiobookCreate:(title,chapters)=>invoke('audiobook_create',{title,chapters}),
  audiobookPage:(after,query)=>invoke('audiobook_page',{after,query:query??null}),
  audiobookGet:id=>invoke('audiobook_get',{id}),
  audiobookSelect:(id,current,expectedRevision)=>invoke('audiobook_select',{id,current,expectedRevision}),
  audioOpen:id=>invoke('audio_open',{id}),
  audioOpenGroup:(id,target,expectedRevision)=>invoke('audio_open_group',{id,target:target??null,expectedRevision:expectedRevision??null}),
  audioCurrent:()=>invoke('audio_current'),
  audioClose:()=>invoke('audio_close'),
  audioChapters:id=>invoke('audio_chapters',{id}),
  audioControl:(action,positionMs,value,expectedId)=>invoke('audio_control',{action,positionMs:positionMs??null,value:value??null,expectedId:expectedId??null}),
  catalog:(after,query)=>invoke('catalog_page',{after,query:query??null}),
  importTxt:()=>invoke('import_txt'),
  openTxt:editionId=>invoke('open_txt',{editionId}),
  savePosition:(editionId,byteOffset,expectedRevision)=>invoke('save_position',{editionId,byteOffset,expectedRevision}),
};
