<script lang="ts">
  import {onDestroy,untrack} from 'svelte';
  import {client,type Book,type Cursor,type MediaItem,type Audiobook,type PlatformCapabilities} from './client';
  import {nextMatchPage} from './catalog-search';
  let {busy,audioBusy,platform,onBook,onMedia,onAudiobook,onEdit,onEditSeries,collectionQuery}:{
    busy:boolean;audioBusy:boolean;platform:PlatformCapabilities|null;
    collectionQuery:{id:string;name:string;serial:number}|null;
    onBook:(b:Book)=>void;onMedia:(m:MediaItem)=>void;onAudiobook:(b:Audiobook)=>void;onEdit:(m:MediaItem)=>void;onEditSeries:(kind:'txt'|'audiobook',id:string,title:string)=>void;
  }=$props();
  let query=$state('');
  let applied=$state('');
  let books=$state<Book[]>([]),media=$state<MediaItem[]>([]),groups=$state<Audiobook[]>([]);
  let txtNext=$state<Cursor|null>(null),mediaNext=$state<string|null>(null),groupNext=$state<string|null>(null);
  let loading=$state(false),error=$state('');
  let generation=0;
  let lastCollectionSerial=0;
  let collectionName=$state('');
  $effect(()=>{
    const request=collectionQuery;
    if(request&&request.serial!==lastCollectionSerial){
      lastCollectionSerial=request.serial;
      untrack(()=>{query='collection:'+request.id;search(request.name);});
    }
  });
  onDestroy(()=>{generation++;});
  function clear(){
    generation++;applied='';collectionName='';books=[];media=[];groups=[];
    txtNext=null;mediaNext=null;groupNext=null;loading=false;error='';
  }
  async function load(kind:'all'|'txt'|'media'|'groups'){
    const token=++generation,q=applied,current=()=>token===generation;
    loading=true;error='';
    try{
      if(kind==='all'||kind==='txt'){
        const p=await nextMatchPage<Book,Cursor>(async after=>{const r=await client.catalog(after,q);return {items:r.books,next:r.next_after};},txtNext,current);
        if(!p||!current())return;
        books=[...books,...p.items.filter(b=>!books.some(old=>old.edition_id===b.edition_id))];txtNext=p.next;
      }
      if(kind==='all'||kind==='media'){
        const p=await nextMatchPage<MediaItem,string>(after=>client.media(after,q),mediaNext,current);
        if(!p||!current())return;
        media=[...media,...p.items.filter(m=>!media.some(old=>old.id===m.id))];mediaNext=p.next;
      }
      if(kind==='all'||kind==='groups'){
        const p=await nextMatchPage<Audiobook,string>(after=>client.audiobookPage(after,q),groupNext,current);
        if(!p||!current())return;
        groups=[...groups,...p.items.filter(b=>!groups.some(old=>old.id===b.id))];groupNext=p.next;
      }
    }catch(e){if(current())error=String(e);}
    finally{if(current())loading=false;}
  }
  function search(name=''){
    const q=query.trim();clear();
    if(!q)return;
    if(new TextEncoder().encode(q).length>1024){error='Запрос слишком длинный.';return;}
    applied=q;collectionName=name;void load('all');
  }
</script>

<section class="details-panel" aria-label="Поиск по библиотеке">
  <form class="import-actions" onsubmit={e=>{e.preventDefault();search();}}>
    <label class="search"><span>⌕</span><input bind:value={query} maxlength="1024" placeholder="Название, автор, серия или тег" aria-label="Поиск по всей локальной библиотеке"/></label>
    <button class="primary" type="submit" disabled={busy||!platform||!query.trim()}>Найти</button>
    {#if applied||query}<button class="secondary" type="button" onclick={()=>{clear();query='';}}>Очистить</button>{/if}
  </form>
  <p>Для точного поиска по тегу: tag:фэнтези.</p>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if applied}
    <div class="section-title"><h2>Результаты: {collectionName||applied}</h2><span>{books.length+media.length+groups.length}</span></div>
    {#if loading}<p role="status">Поиск по библиотеке…</p>{/if}
    {#if !loading&&!error&&!books.length&&!media.length&&!groups.length&&!txtNext&&!mediaNext&&!groupNext}<p>Ничего не найдено.</p>{/if}
    {#each books as book (book.edition_id)}
      <div class="audiobook-entry"><strong>{book.title} · TXT</strong><button class="secondary" disabled={busy} onclick={()=>onBook(book)}>Открыть</button><button class="secondary" disabled={busy} onclick={()=>onEditSeries('txt',book.edition_id,book.title)}>Сведения</button></div>
    {/each}
    {#if txtNext}<button class="secondary" disabled={busy||loading} onclick={()=>void load('txt')}>Ещё TXT</button>{/if}
    {#each media as item (item.id)}
      <div class="audiobook-entry"><strong>{item.title} · {item.format.toUpperCase()}</strong><div><button class="secondary" disabled={busy||audioBusy||!platform||item.audio&&!platform.audio||item.format==='pdf'&&!platform.pdf} onclick={()=>onMedia(item)}>Открыть</button><button class="secondary" disabled={busy} onclick={()=>onEdit(item)}>Сведения</button></div></div>
    {/each}
    {#if mediaNext}<button class="secondary" disabled={busy||loading} onclick={()=>void load('media')}>Ещё книги и аудиофайлы</button>{/if}
    {#each groups as book (book.id)}
      <div class="audiobook-entry"><strong>{book.title} · {book.chapters.length} глав</strong><button class="secondary" disabled={busy||audioBusy||!platform?.audio} onclick={()=>onAudiobook(book)}>Продолжить</button><button class="secondary" disabled={busy} onclick={()=>onEditSeries('audiobook',book.id,book.title)}>Сведения</button></div>
    {/each}
    {#if groupNext}<button class="secondary" disabled={busy||loading} onclick={()=>void load('groups')}>Ещё аудиокниги</button>{/if}
    {#if error}<button class="secondary" disabled={busy||loading} onclick={()=>search(collectionName)}>Повторить поиск</button>{/if}
  {/if}
</section>
