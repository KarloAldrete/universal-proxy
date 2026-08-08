//! Universal Proxy v2.2 — Pinocchio (OPTIMIZADO)
//! 
//! VERSIÓN OPTIMIZADA:
//! - Sin heap allocations (no Vec)
//! - MaybeUninit usado correctamente (sin UB)
//! - Stack-only, máxima eficiencia

#![no_std]

use core::mem::MaybeUninit;

use pinocchio::{
    program_entrypoint,
    no_allocator,
    nostd_panic_handler,
    account::AccountView,
    address::Address,
    error::ProgramError,
    instruction::{InstructionView, InstructionAccount},
    cpi::invoke_with_bounds,
    ProgramResult,
};

// Constantes
const PROFIT_MODE_TOKEN_ONLY: u8 = 0x01;
const MAX_CPI_ACCS: usize = 15;  // Reducido para eficiencia
const MAX_IX_DATA: usize = 256;  // Reducido para Orca/Raydium
const MAX_INSTRUCTIONS: usize = 3;

// Token Program ID
const TOKEN_PROGRAM_ID: [u8; 32] = [
    6, 221, 246, 225, 215, 101, 161, 147,
    217, 203, 225, 70, 206, 235, 121, 172,
    28, 180, 133, 237, 95, 91, 55, 145,
    58, 140, 245, 133, 126, 255, 0, 169,
];

// WHITELIST DE PROGRAMAS
const ALLOWED_PROGRAMS: &[[u8; 32]] = &[
    [14, 3, 104, 95, 142, 144, 144, 83, 228, 88, 18, 28, 102, 245, 167, 106, 237, 199, 112, 106, 161, 28, 130, 248, 170, 149, 42, 143, 43, 120, 121, 169], // Orca Whirlpool
    [75, 217, 73, 196, 54, 2, 195, 63, 32, 119, 144, 237, 22, 163, 82, 76, 161, 185, 151, 92, 241, 33, 162, 169, 12, 255, 236, 125, 248, 182, 138, 205], // Raydium AMM v4
    [165, 213, 202, 158, 4, 207, 93, 181, 144, 183, 20, 186, 47, 227, 44, 177, 89, 19, 63, 193, 193, 146, 183, 34, 87, 253, 7, 211, 156, 176, 64, 30], // Raydium CLMM
    [4, 233, 225, 47, 188, 132, 232, 38, 201, 50, 204, 233, 226, 100, 12, 206, 21, 89, 12, 28, 98, 115, 176, 146, 87, 8, 186, 59, 133, 32, 176, 188], // Meteora DLMM
];

// Owner — the only key allowed to invoke this program.
//
// PLACEHOLDER: the all-zero pubkey (11111111111111111111111111111111). Nobody can
// sign for it, so the program is inert exactly as published. Replace it with the 32
// raw bytes of your own wallet before building and deploying.
const OWNER: [u8; 32] = [0u8; 32];

program_entrypoint!(process_instruction);
no_allocator!();
nostd_panic_handler!();

struct Ix {
    pid_off: usize,
    accs_off: usize,
    num_accs: usize,
    data_off: usize,
    data_len: usize,
    next: usize,
}

fn parse_ix(data: &[u8], off: usize) -> Result<Ix, ProgramError> {
    let end_pid = off + 32;
    if end_pid > data.len() {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    let num_accs = data[end_pid] as usize;
    if num_accs > MAX_CPI_ACCS {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    let accs_off = end_pid + 1;
    let end_accs = accs_off + num_accs * 3;
    
    if end_accs + 2 > data.len() {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    let data_len = u16::from_le_bytes([data[end_accs], data[end_accs + 1]]) as usize;
    if data_len > MAX_IX_DATA {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    let data_off = end_accs + 2;
    let next = data_off + data_len;
    
    if next > data.len() {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    Ok(Ix { pid_off: off, accs_off, num_accs, data_off, data_len, next })
}

/// ✅ VERSIÓN CORREGIDA DE INVOKE_CPI
/// 
/// En lugar de crear el slice desde MaybeUninit (que causa UB),
/// construimos el array directamente y creamos el slice desde elementos inicializados.
fn invoke_cpi_safe(
    accounts: &[AccountView],
    data: &[u8],
    ix: &Ix,
    override_data: Option<&[u8]>,
) -> ProgramResult {
    if ix.num_accs > MAX_CPI_ACCS {
        return Err(ProgramError::InvalidInstructionData);
    }

    // Extraer y validar Program ID
    let program_id_bytes = <[u8; 32]>::try_from(&data[ix.pid_off..ix.pid_off + 32])
        .map_err(|_| ProgramError::InvalidInstructionData)?;
    
    let program_id = Address::new_from_array(program_id_bytes);

    // Verificar whitelist
    if !ALLOWED_PROGRAMS.contains(&program_id_bytes) {
        return Err(ProgramError::IllegalOwner);
    }

    // ✅ SOLUCIÓN: Array fijo inicializado en stack
    // Usamos MaybeUninit solo para el storage, pero nunca creamos un slice desde él
    let mut iaccs_storage: [MaybeUninit<InstructionAccount>; MAX_CPI_ACCS] = 
        [const { MaybeUninit::uninit() }; MAX_CPI_ACCS];
    
    let mut p = ix.accs_off;
    for i in 0..ix.num_accs {
        let idx = data[p] as usize;
        let is_signer = data[p + 1] != 0;
        let is_writable = data[p + 2] != 0;
        p += 3;

        // Validar índice
        if idx >= accounts.len() {
            return Err(ProgramError::InvalidArgument);
        }

        // Escribir en storage
        iaccs_storage[i] = MaybeUninit::new(InstructionAccount::new(
            accounts[idx].address(),
            is_writable,
            is_signer,
        ));
    }

    // ✅ SOLUCIÓN: Crear slice manualmente desde elementos inicializados
    // Esto es seguro porque sabemos que los primeros num_accs elementos están inicializados
    let iaccs: &[InstructionAccount] = unsafe {
        core::slice::from_raw_parts(
            &iaccs_storage[0] as *const MaybeUninit<InstructionAccount> as *const InstructionAccount,
            ix.num_accs
        )
    };

    // Crear array de referencias a accounts
    let mut arefs_storage: [Option<&AccountView>; MAX_CPI_ACCS] = [None; MAX_CPI_ACCS];
    let mut p2 = ix.accs_off;
    for i in 0..ix.num_accs {
        let idx = data[p2] as usize;
        p2 += 3;
        arefs_storage[i] = Some(&accounts[idx]);
    }
    
    // Crear slice de referencias
    let arefs: &[&AccountView] = unsafe {
        core::slice::from_raw_parts(
            &arefs_storage[0] as *const Option<&AccountView> as *const &AccountView,
            ix.num_accs
        )
    };

    let ix_data = match override_data {
        Some(d) => d,
        None => &data[ix.data_off..ix.data_off + ix.data_len],
    };

    let instruction = InstructionView {
        program_id: &program_id,
        accounts: iaccs,
        data: ix_data,
    };

    invoke_with_bounds::<MAX_CPI_ACCS>(&instruction, arefs)
}

fn run_n(
    accounts: &[AccountView],
    data: &[u8],
    mut off: usize,
    count: usize,
) -> Result<usize, ProgramError> {
    for _ in 0..count {
        let ix = parse_ix(data, off)?;
        invoke_cpi_safe(accounts, data, &ix, None)?;
        off = ix.next;
    }
    Ok(off)
}

#[inline(always)]
fn read_i64(data: &[u8], off: usize) -> i64 {
    i64::from_le_bytes([
        data[off], data[off+1], data[off+2], data[off+3],
        data[off+4], data[off+5], data[off+6], data[off+7],
    ])
}

#[inline(always)]
fn read_u64(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        data[off], data[off+1], data[off+2], data[off+3],
        data[off+4], data[off+5], data[off+6], data[off+7],
    ])
}

fn get_token_balance(account: &AccountView) -> Result<u64, ProgramError> {
    // Verificar owner
    if unsafe { account.owner() }.to_bytes() != TOKEN_PROGRAM_ID {
        return Err(ProgramError::IllegalOwner);
    }
    
    let data = account.try_borrow()?;
    
    if data.len() < 165 {
        return Err(ProgramError::InvalidAccountData);
    }
    
    // Verificar discriminante
    if data[108] != 1 {
        return Err(ProgramError::InvalidAccountData);
    }
    
    Ok(read_u64(&data, 64))
}

pub fn process_instruction(
    _program_id: &Address,
    accounts: &[AccountView],
    instruction_data: &[u8],
) -> ProgramResult {
    if instruction_data.len() < 16 {
        return Err(ProgramError::InvalidInstructionData);
    }

    let data = instruction_data;

    // Parsear header
    let wallet_idx = data[0] as usize;
    let profit_token_idx = data[1] as usize;
    let intermediate_token_idx = data[2] as usize;
    let min_profit = read_i64(data, 3);
    let sell_ix_index = data[11] as usize;
    let sell_amount_offset = u16::from_le_bytes([data[12], data[13]]) as usize;
    let profit_mode = data[14];
    let num_ix = data[15] as usize;

    // Validaciones
    if wallet_idx >= accounts.len() ||
       profit_token_idx >= accounts.len() || 
       intermediate_token_idx >= accounts.len() {
        return Err(ProgramError::InvalidInstructionData);
    }

    // Verificar que son token accounts válidos
    let _ = get_token_balance(&accounts[profit_token_idx])?;
    let _ = get_token_balance(&accounts[intermediate_token_idx])?;

    // Owner + signer check
    if !accounts[wallet_idx].is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    
    if accounts[wallet_idx].address().to_bytes() != OWNER {
        return Err(ProgramError::MissingRequiredSignature);
    }

    if num_ix < 2 || num_ix > MAX_INSTRUCTIONS || sell_ix_index >= num_ix {
        return Err(ProgramError::InvalidInstructionData);
    }

    let initial_sol = accounts[wallet_idx].lamports();
    let initial_token = get_token_balance(&accounts[profit_token_idx])?;

    // Ejecutar pre-sell
    let mut off = 16;
    off = run_n(accounts, data, off, sell_ix_index)?;

    // Leer balance intermedio
    let intermediate_balance = get_token_balance(&accounts[intermediate_token_idx])?;
    if intermediate_balance == 0 {
        return Err(ProgramError::Custom(2));
    }

    // Parsear sell
    let sell_ix = parse_ix(data, off)?;
    
    // Validar offset
    if sell_amount_offset + 8 > MAX_IX_DATA || sell_amount_offset + 8 > sell_ix.data_len {
        return Err(ProgramError::InvalidInstructionData);
    }

    // Preparar buffer
    if sell_ix.data_len > MAX_IX_DATA {
        return Err(ProgramError::InvalidInstructionData);
    }
    
    let mut sell_buf = [0u8; MAX_IX_DATA];
    sell_buf[..sell_ix.data_len].copy_from_slice(
        &data[sell_ix.data_off..sell_ix.data_off + sell_ix.data_len]
    );
    sell_buf[sell_amount_offset..sell_amount_offset + 8]
        .copy_from_slice(&intermediate_balance.to_le_bytes());

    // Ejecutar sell
    invoke_cpi_safe(accounts, data, &sell_ix, Some(&sell_buf[..sell_ix.data_len]))?;
    off = sell_ix.next;

    // Post-sell
    let remaining = num_ix - sell_ix_index - 1;
    run_n(accounts, data, off, remaining)?;

    // Verificar profit
    let final_token = get_token_balance(&accounts[profit_token_idx])?;
    let token_delta = final_token as i64 - initial_token as i64;

    let net_profit = if profit_mode == PROFIT_MODE_TOKEN_ONLY {
        token_delta
    } else {
        let final_sol = accounts[wallet_idx].lamports();
        let sol_delta = final_sol as i64 - initial_sol as i64;
        token_delta + sol_delta
    };

    if net_profit < min_profit {
        return Err(ProgramError::Custom(1));
    }

    Ok(())
}
