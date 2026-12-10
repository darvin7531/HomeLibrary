import { invoke } from '@tauri-apps/api/core';
export interface Book {edition_id:string;title:string;hash:string;bytes:number}
export interface Cursor {title:string;edition_id:string}
export interface Page {books:Book[];next_after:Cursor|null}
export interface Position {byte_offset:number;revision:number}
export interface OpenBook {text:string;position:Position}
export interface ClientPort {
  catalog(after:Cursor|null):Promise<Page>;
  importTxt():Promise<Book|null>;
  openTxt(editionId:string):Promise<OpenBook>;
  savePosition(editionId:string,byteOffset:number,expectedRevision:number):Promise<Position>;
}
export const client:ClientPort={
  catalog:after=>invoke('catalog_page',{after}),
  importTxt:()=>invoke('import_txt'),
  openTxt:editionId=>invoke('open_txt',{editionId}),
  savePosition:(editionId,byteOffset,expectedRevision)=>invoke('save_position',{editionId,byteOffset,expectedRevision}),
};
