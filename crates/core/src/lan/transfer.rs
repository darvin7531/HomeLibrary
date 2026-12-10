use super::{LanPeer,LanClientTls,LanEndpoint,TXT_RANGE,TXT_DATA,invalid,write_frame,read_frame};
use crate::{Book,Result,history::OpId,transfer::{TXT_RANGE_BYTES,check_range}};
impl LanPeer {
    pub fn fetch_txt_range(&self,tls:&LanClientTls,endpoint:&LanEndpoint,run:OpId,offset:u64,length:usize)->Result<Vec<u8>> {
        check_range(offset,length)?;
        let mut stream=self.connect(tls,endpoint.address,endpoint.name.clone(),endpoint.device)?;
        let mut request=vec![TXT_RANGE];
        request.extend_from_slice(run.origin.as_bytes());
        request.extend_from_slice(&run.seq.to_be_bytes());
        request.extend_from_slice(&offset.to_be_bytes());
        request.extend_from_slice(&(length as u32).to_be_bytes());
        write_frame(&mut stream,&request)?;
        let response=read_frame(&mut stream,length+9)?;
        if response.len()!=length+9||response[0]!=TXT_DATA||response[1..9]!=offset.to_be_bytes(){
            return Err(invalid("unexpected shared TXT range"));
        }
        Ok(response[9..].to_vec())
    }

    /// Download only an already locally known signed TXT declaration.
    /// Bounded 16 MiB buffer; final SHA-256 and UTF-8 checked by CAS before
    /// publication. An interrupted attempt restarts; durable resume later.
    pub fn download_shared_txt(&self,tls:&LanClientTls,endpoint:&LanEndpoint,run:OpId)->Result<Book> {
        let item=self.runtime.shared_txt(self.anchor.clone(),run)?.wait()?;
        let mut data=Vec::with_capacity(item.space.byte_len as usize);
        while (data.len() as u64)<item.space.byte_len {
            let offset=data.len() as u64;
            let length=(item.space.byte_len-offset).min(TXT_RANGE_BYTES as u64) as usize;
            data.extend(self.fetch_txt_range(tls,endpoint,run,offset,length)?);
        }
        self.runtime.install_shared_txt(self.anchor.clone(),run,data)?.wait()
    }
}
