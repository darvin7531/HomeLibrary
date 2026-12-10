<script lang="ts">
  import {onMount} from 'svelte';
  import {client,type Book,type Cursor,type Position,type MediaItem,type AudioStatus,type AudioAction} from './client';
  import {pageStarts,type PageStart} from './reader';
  type Reader={book:Book;text:string;pages:PageStart[];page:number;position:Position};
  let books=$state<Book[]>([]);
  let cursor=$state<Cursor|null>(null);
  let media=$state<MediaItem[]>([]);
  let mediaCursor=$state<string|null>(null);
  let audio=$state<AudioStatus|null>(null);
  let audioBusy=$state(false);
  let audioError=$state('');
  let audioTimer:ReturnType<typeof setInterval>|undefined;
  let filter=$state<'all'|'text'|'audio'>('all');
  let visibleMedia=$derived(media.filter(m=>(filter==='all'||(filter==='audio'?m.audio:!m.audio))&&m.title.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
  let reader=$state<Reader|null>(null);
  let route=$state<'home'|'library'>('library');
  let query=$state('');
  let busy=$state(false);
  let ready=$state(false);
  let error=$state('');
  let notice=$state('');
  let visible=$derived(books.filter(b=>filter!=='audio'&&b.title.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
  let currentText=$derived(reader ? reader.text.slice(reader.pages[reader.page].index,reader.pages[reader.page+1]?.index ?? reader.text.length) : '');
  function showError(e:unknown){error=typeof e==='string'?e:e instanceof Error?e.message:String(e);}
  async function load(reset=false){
    const p=await client.catalog(reset?null:cursor);
    books=reset?p.books:[...books,...p.books.filter(b=>!books.some(old=>old.edition_id===b.edition_id))];
    cursor=p.next_after;
    ready=true;
    if(reset){const m=await client.media(null);media=m.items;mediaCursor=m.next;}
  }
  async function action(run:()=>Promise<void>){
    if(busy)return;
    busy=true;error='';notice='';
    try{await run();}catch(e){showError(e);}finally{busy=false;}
  }
  onMount(()=>{
    void action(()=>load(true));
    audioTimer=setInterval(()=>{if(audio&&!audioBusy)void audioCommand('status');},2500);
    return ()=>{if(audioTimer!==undefined)clearInterval(audioTimer);};
  });
  async function audioCommand(command:AudioAction,position?:number){
    if(audioBusy||!audio)return;
    audioBusy=true;audioError='';
    try{audio=await client.audioControl(command,position);}
    catch(e){audioError=String(e);if(command==='status'&&audioTimer!==undefined){clearInterval(audioTimer);audioTimer=undefined;}}
    finally{audioBusy=false;}
  }
  function openMedia(item:MediaItem){
    if(!item.audio){notice='Файл сохранён. Просмотр '+item.format.toUpperCase()+' будет добавлен отдельно.';return;}
    if(audioBusy)return;
    audioBusy=true;audioError='';
    void client.audioOpen(item.id).then(result=>{
      audio=result;
      if(audioTimer===undefined)audioTimer=setInterval(()=>{if(audio&&!audioBusy)void audioCommand('status');},2500);
    }).catch(e=>{audio=null;audioError=String(e);}).finally(()=>{audioBusy=false;});
  }
  function importMedia(){void action(async()=>{
    const m=await client.importMedia();
    if(m){await load(true);notice='Файл добавлен: '+m.title;}
  });}
  function moreMedia(){void action(async()=>{
    const m=await client.media(mediaCursor);
    media=[...media,...m.items.filter(x=>!media.some(old=>old.id===x.id))];mediaCursor=m.next;
  });}
  function time(ms:number){const s=Math.floor(ms/1000);return Math.floor(s/3600)+':'+String(Math.floor(s/60)%60).padStart(2,'0')+':'+String(s%60).padStart(2,'0');}

  function importBook(){void action(async()=>{
    const b=await client.importTxt();
    if(b){await load(true);notice='Книга добавлена: '+b.title;}
  });}
  function openBook(book:Book){void action(async()=>{
    const data=await client.openTxt(book.edition_id);
    const pages=pageStarts(data.text,data.position.byte_offset);
    const page=pages.findIndex(p=>p.offset===data.position.byte_offset);
    if(page<0)throw new Error('Не удалось восстановить позицию');
    reader={book,text:data.text,pages,page,position:data.position};
  });}
  function move(delta:number){void action(async()=>{
    if(!reader)return;
    const target=reader.page+delta;
    if(target<0||target>=reader.pages.length)return;
    const saved=await client.savePosition(reader.book.edition_id,reader.pages[target].offset,reader.position.revision);
    reader.position=saved;reader.page=target;
    document.getElementById('reading-text')?.scrollIntoView({block:'start'});
  });}
  function finish(){void action(async()=>{
    if(!reader)return;
    const saved=await client.savePosition(reader.book.edition_id,reader.book.bytes,reader.position.revision);
    reader.position=saved;
    reader.pages=pageStarts(reader.text,saved.byte_offset);reader.page=reader.pages.length-1;
    notice='Позиция сохранена. Книга дочитана.';
  });}
  function navigate(next:'home'|'library'){if(!busy){route=next;reader=null;error='';notice='';}}
  function size(bytes:number){return bytes>=1048576?(bytes/1048576).toFixed(1)+' МиБ':Math.ceil(bytes/1024)+' КиБ';}
</script>

<div class="shell">
  <aside class="sidebar">
    <div class="brand"><div class="brand-icon">H</div><div>HomeLibrary<small>Личная библиотека</small></div></div>
    <div class="nav-label">БИБЛИОТЕКА</div>
    <nav aria-label="Разделы">
      <button class:chosen={!reader&&route==='home'} disabled={busy} onclick={()=>navigate('home')}>Главная</button>
      <button class:chosen={!!reader||route==='library'} disabled={busy} onclick={()=>navigate('library')}>Книги</button>
      <button disabled title="В разработке">История <span>Скоро</span></button>
      <button disabled title="В разработке">Загрузки <span>Скоро</span></button>
      <button disabled title="В разработке">Устройства <span>Скоро</span></button>
    </nav>
    <div class="sidebar-footer"><span class="dot"></span> Локальная библиотека<br/><small>Предварительная версия · E4</small></div>
  </aside>
  <main>
    <header class="topbar"><div class="eyebrow">{reader?'ЧИТАЛКА':route==='home'?'ГЛАВНАЯ':'МОЯ КОЛЛЕКЦИЯ'}</div>
      <div class="local-tag">Офлайн</div></header>
    {#if error}<div class="message error" role="alert">{error}<button onclick={()=>error=''} aria-label="Закрыть сообщение">×</button></div>{/if}
    {#if notice}<div class="message success" role="status">{notice}</div>{/if}
    {#if reader}
      <section class="reader">
        <button class="secondary" disabled={busy} onclick={()=>{reader=null;notice='';error='';}}>← К библиотеке</button>
        <h1>{reader.book.title}</h1>
        <div class="reader-meta">Страница {reader.page+1} из {reader.pages.length} · {Math.floor(reader.position.byte_offset / reader.book.bytes*100)}% · Сохранено локально</div>
        <progress value={reader.position.byte_offset} max={reader.book.bytes} aria-label="Прогресс чтения"></progress>
        <article class="reading-text" id="reading-text">{currentText || 'Конец книги'}</article>
        <div class="reader-controls">
          <button class="secondary" disabled={busy||reader.page===0} onclick={()=>move(-1)}>← Назад</button>
          {#if reader.page+1<reader.pages.length}
            <button class="primary" disabled={busy} onclick={()=>move(1)}>Далее →</button>
          {:else}
            <button class="primary" disabled={busy||reader.position.byte_offset===reader.book.bytes} onclick={finish}>Завершить чтение</button>
          {/if}
        </div>
      </section>
    {:else}
      <section class="hero">
        <div><p class="eyebrow">{route==='home'?'В СВОЁМ ТЕМПЕ':'ВАШИ КНИГИ'}</p><h1>{route==='home'?'Время для чтения':'Библиотека'}</h1><p>Все ваши истории в одном месте, даже без интернета.</p></div>
        <div class="import-actions"><button class="primary" disabled={busy} onclick={importBook}>＋ Импорт TXT</button><button class="secondary" disabled={busy} onclick={importMedia}>＋ Книга / аудио</button></div>
      </section>
      <div class="toolbar">
        <label class="search"><span>⌕</span><input bind:value={query} placeholder="Поиск по загруженным книгам" aria-label="Поиск по загруженным книгам"/></label>
        <button class="secondary" disabled={busy} onclick={()=>void action(()=>load(true))}>Обновить</button>
      </div>
      <div class="filters"><button class:chosen={filter==='all'} onclick={()=>filter='all'}>Все</button><button class:chosen={filter==='text'} onclick={()=>filter='text'}>Книги</button><button class:chosen={filter==='audio'} onclick={()=>filter='audio'}>Аудиокниги</button></div>
      <div class="section-title"><h2>Коллекция</h2><span>{visible.length+visibleMedia.length} показано</span></div>
      {#if !ready&&busy}<p role="status">Загрузка библиотеки…</p>
      {:else if !visible.length&&!visibleMedia.length}
        <div class="empty"><div class="empty-icon">▤</div><h2>{query?'Ничего не найдено':'Здесь пока тихо'}</h2><p>{query?'Попробуйте другой запрос или загрузите следующую страницу.':'Добавьте первый текстовый файл и начните читать.'}</p>{#if !query}<button class="primary" disabled={busy} onclick={importBook}>Добавить книгу</button>{/if}</div>
      {:else}
        <div class="grid">
          {#each visible as book (book.edition_id)}
            <button class="book" disabled={busy} onclick={()=>openBook(book)}>
              <div class="cover"><div class="cover-lines">▤</div><span>TXT</span></div>
              <div class="book-title">{book.title}</div><div class="book-meta">Текст · {size(book.bytes)}</div>
            </button>
          {/each}
          {#each visibleMedia as item (item.id)}
            <button class="book" disabled={busy||audioBusy} onclick={()=>openMedia(item)}>
              <div class="cover" class:audio-cover={item.audio}><div class="cover-lines">{item.audio?'♫':'▤'}</div><span>{item.format.toUpperCase()}</span></div>
              <div class="book-title">{item.title}</div><div class="book-meta">{item.audio?'Аудио':'Файл'} · {size(item.bytes)}</div>
              {#if item.audio&&item.position_ms>0}<div class="book-meta">Позиция {time(item.position_ms)}</div>{/if}
            </button>
          {/each}
        </div>
      {/if}
      {#if mediaCursor}<div class="more"><button class="secondary" disabled={busy} onclick={moreMedia}>Ещё медиафайлы</button></div>{/if}
      {#if cursor}<div class="more"><button class="secondary" disabled={busy} onclick={()=>void action(()=>load())}>Загрузить ещё</button></div>{/if}
    {/if}
    {#if audioError}<div class="message error" role="alert">{audioError}<button onclick={()=>audioError=''} aria-label="Закрыть сообщение">×</button></div>{/if}
    {#if audio}
      <section class="mini-player" aria-label="Аудиоплеер">
        <div class="player-title"><strong>{audio.title}</strong><small>{time(audio.position_ms)} / {audio.duration_ms===null?'—':time(audio.duration_ms)}</small></div>
        <div class="player-controls">
          <button class="secondary" disabled={audioBusy} onclick={()=>void audioCommand('seek',Math.max(0,(audio?.position_ms??0)-15000))}>−15 с</button>
          <button class="primary" disabled={audioBusy} onclick={()=>void audioCommand(audio?.playing?'pause':'play')}>{audio.playing?'Пауза':'Играть'}</button>
          <button class="secondary" disabled={audioBusy||audio.duration_ms===null} onclick={()=>void audioCommand('seek',Math.min(audio?.duration_ms??0,(audio?.position_ms??0)+15000))}>+15 с</button>
        </div>
        <input aria-label="Позиция аудио" type="range" min="0" max={audio.duration_ms??1} value={audio.position_ms} disabled={audioBusy||audio.duration_ms===null} onchange={(e)=>void audioCommand('seek',Number(e.currentTarget.value))}/>
      </section>
    {/if}
    {#if busy}<div class="activity" role="status">Выполняется операция…</div>{/if}
  </main>
</div>
