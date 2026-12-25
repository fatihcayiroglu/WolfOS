//! Strict second split-ring completion contract for real QEMU GET_EDID.
//! Host-testable, no MMIO or DMA, never treats a sent request as completion.
pub const EDID_RESPONSE_BYTES:u32=1056;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{PriorNotCompleted,MissingSecondCompletion,WrongDescriptor,WrongLength}
/// The GET_EDID that is completion `expected` of the queue: the second for
/// scanout 0, the third for a second scanout.
pub fn validate_at(prior_done:bool,expected:u16,used_idx:u16,used_id:u32,used_len:u32)->Result<(),Error>{
    if !prior_done{return Err(Error::PriorNotCompleted);}
    if used_idx!=expected{return Err(Error::MissingSecondCompletion);}
    if used_id!=0{return Err(Error::WrongDescriptor);}
    if used_len!=EDID_RESPONSE_BYTES{return Err(Error::WrongLength);}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_second_completion(){assert_eq!(validate_at(true,2,2,0,1056),Ok(()));}
    #[test]fn a_later_edid_must_be_exactly_its_own_completion(){
        assert_eq!(validate_at(true,3,3,0,1056),Ok(()));
        assert_eq!(validate_at(true,3,2,0,1056),Err(Error::MissingSecondCompletion));
        assert_eq!(validate_at(true,3,4,0,1056),Err(Error::MissingSecondCompletion));
        assert_eq!(validate_at(false,3,3,0,1056),Err(Error::PriorNotCompleted));
        assert_eq!(validate_at(true,3,3,0,24),Err(Error::WrongLength));
    }
    #[test]fn cannot_mistake_first_completion_for_edid(){
        assert_eq!(validate_at(true,2,1,0,1056),Err(Error::MissingSecondCompletion));
        assert_eq!(validate_at(false,2,2,0,1056),Err(Error::PriorNotCompleted));
    }
    #[test]fn cannot_accept_stale_or_truncated_dma(){
        assert_eq!(validate_at(true,2,2,1,1056),Err(Error::WrongDescriptor));
        assert_eq!(validate_at(true,2,2,0,32),Err(Error::WrongLength));
        assert_eq!(validate_at(true,2,3,0,1056),Err(Error::MissingSecondCompletion));
        assert_eq!(validate_at(true,2,u16::MAX,0,1056),Err(Error::MissingSecondCompletion));
        assert_eq!(validate_at(true,2,2,0,1057),Err(Error::WrongLength));
        assert_eq!(validate_at(true,2,2,0,u32::MAX),Err(Error::WrongLength));
    }
}
