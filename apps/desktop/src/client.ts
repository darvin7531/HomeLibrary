import { invoke } from '@tauri-apps/api/core';
export interface Book {edition_id:string;title:string;hash:string;bytes:number}
export interface Cursor {title:string;edition_id:string}
export interface Page {books:Book[];next_after:Cursor|null}
export interface Position {byte_offset:number;revision:number}
export interface OpenBook {text:string;position:Position}
export interface MediaItem {id:string;title:string;format:string;bytes:number;position_ms:number;audio:boolean}
export interface MediaPage {items:MediaItem[];next:string|null}
export interface AudioStatus {id:string;title:string;position_ms:number;duration_ms:number|null;playing:boolean;ended:boolean}
export type AudioAction='play'|'pause'|'seek'|'status';
export interface Chapter {title:string;byte_offset:number}
export interface OpenEbook extends OpenBook {chapters:Chapter[]}
export interface PdfPage {page:number;pages:number;revision:number;png:string}
export interface ClientPort {
  openPdf(id:string):Promise<PdfPage>;
  pdfPage(id:string,page:number,expectedRevision:number):Promise<PdfPage>;
  closePdf(id:string):Promise<void>;
  openEbook(id:string):Promise<OpenEbook>;
  saveEbookPosition(id:string,byteOffset:number,expectedRevision:number):Promise<Position>;
  closeEbook(id:string):Promise<void>;
  media(after:string|null):Promise<MediaPage>;
  importMedia():Promise<MediaItem|null>;
  audioOpen(id:string):Promise<AudioStatus>;
  audioControl(action:AudioAction,positionMs?:number):Promise<AudioStatus>;
  catalog(after:Cursor|null):Promise<Page>;
  importTxt():Promise<Book|null>;
  openTxt(editionId:string):Promise<OpenBook>;
  savePosition(editionId:string,byteOffset:number,expectedRevision:number):Promise<Position>;
}
export const client:ClientPort={
  openPdf:id=>invoke('open_pdf',{id}),
  pdfPage:(id,page,expectedRevision)=>invoke('pdf_page',{id,page,expectedRevision}),
  closePdf:id=>invoke('close_pdf',{id}),
  openEbook:id=>invoke('open_ebook',{id}),
  saveEbookPosition:(id,byteOffset,expectedRevision)=>invoke('save_ebook_position',{id,byteOffset,expectedRevision}),
  closeEbook:id=>invoke('close_ebook',{id}),
  media:after=>invoke('media_page',{after}),
  importMedia:()=>invoke('import_media'),
  audioOpen:id=>invoke('audio_open',{id}),
  audioControl:(action,positionMs)=>invoke('audio_control',{action,positionMs:positionMs??null}),
  catalog:after=>invoke('catalog_page',{after}),
  importTxt:()=>invoke('import_txt'),
  openTxt:editionId=>invoke('open_txt',{editionId}),
  savePosition:(editionId,byteOffset,expectedRevision)=>invoke('save_position',{editionId,byteOffset,expectedRevision}),
};
