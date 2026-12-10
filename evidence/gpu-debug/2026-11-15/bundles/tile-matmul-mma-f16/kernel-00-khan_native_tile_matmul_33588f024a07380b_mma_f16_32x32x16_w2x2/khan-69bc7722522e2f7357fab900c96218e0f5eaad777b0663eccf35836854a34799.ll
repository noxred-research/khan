; Khan experimental collective-nvptx-0, no device qualification.
target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()
declare token @llvm.experimental.convergence.entry()
declare token @llvm.experimental.convergence.loop()
declare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)
declare { float, float, float, float } @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(<2 x half>, <2 x half>, <2 x half>, <2 x half>, <2 x half>, <2 x half>, float, float, float, float)
@sh = internal addrspace(3) global [1056 x i32] undef, align 16
define ptx_kernel void @khan_native_tile_matmul_33588f024a07380b_mma_f16_32x32x16_w2x2(ptr addrspace(1) %b0, i64 %len0, ptr addrspace(1) %b1, i64 %len1, ptr addrspace(1) %b2, i64 %len2, i32 %p0, i32 %p1, i32 %p2, i32 %length, ptr addrspace(1) %fault) convergent "nvvm.reqntid"="128,1,1" {
entry:
  %conv = call token @llvm.experimental.convergence.entry()
  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
  %bx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()
  %by = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()
  %bz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()
  %rowbase = mul i32 %by, 32
  %colbase = mul i32 %bx, 32
  %bz64 = zext i32 %bz to i64
  %m64 = zext i32 %p0 to i64
  %k64 = zext i32 %p1 to i64
  %n64 = zext i32 %p2 to i64
  %bzm = mul i64 %bz64, %m64
  %mn = mul i64 %m64, %n64
  %bzmn = mul i64 %bz64, %mn
  %lane = and i32 %tid, 31
  %warp = lshr i32 %tid, 5
  %wy = lshr i32 %warp, 1
  %wx = and i32 %warp, 1
  %g = lshr i32 %lane, 2
  %t = and i32 %lane, 3
  %wyoff = mul i32 %wy, 16
  %wxoff = mul i32 %wx, 16
  %t4 = add i32 %t, 4
  %kplus = add i32 %p1, 15
  %kblocks = lshr i32 %kplus, 4
  %hasloop = icmp ne i32 %kblocks, 0
  br i1 %hasloop, label %pro, label %after
pro:
  %a_1 = add i32 %tid, 0
  %r_2 = lshr i32 %a_1, 4
  %n_3 = and i32 %a_1, 15
  %a_4 = add i32 %rowbase, %r_2
  %a_5 = add i32 0, %n_3
  %c_6 = icmp ult i32 %a_4, %p0
  %c_7 = icmp ult i32 %a_5, %p1
  %v_8 = and i1 %c_6, %c_7
  br i1 %v_8, label %ld_9, label %ldj_10
ld_9:
  %z_11 = zext i32 %a_4 to i64
  %z_12 = zext i32 %a_5 to i64
  %g_13 = mul i64 %bz64, %m64
  %g_14 = add i64 %g_13, %z_11
  %g_15 = mul i64 %g_14, %k64
  %g_16 = add i64 %g_15, %z_12
  %gp_17 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_16
  %lb_18 = load i32, ptr addrspace(1) %gp_17, align 4
  br label %ldj_10
ldj_10:
  %vb_19 = phi i32 [ 0, %pro ], [ %lb_18, %ld_9 ]
  %a_20 = add i32 %tid, 128
  %r_21 = lshr i32 %a_20, 4
  %n_22 = and i32 %a_20, 15
  %a_23 = add i32 %rowbase, %r_21
  %a_24 = add i32 0, %n_22
  %c_25 = icmp ult i32 %a_23, %p0
  %c_26 = icmp ult i32 %a_24, %p1
  %v_27 = and i1 %c_25, %c_26
  br i1 %v_27, label %ld_28, label %ldj_29
ld_28:
  %z_30 = zext i32 %a_23 to i64
  %z_31 = zext i32 %a_24 to i64
  %g_32 = mul i64 %bz64, %m64
  %g_33 = add i64 %g_32, %z_30
  %g_34 = mul i64 %g_33, %k64
  %g_35 = add i64 %g_34, %z_31
  %gp_36 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_35
  %lb_37 = load i32, ptr addrspace(1) %gp_36, align 4
  br label %ldj_29
ldj_29:
  %vb_38 = phi i32 [ 0, %ldj_10 ], [ %lb_37, %ld_28 ]
  %a_39 = add i32 %tid, 256
  %r_40 = lshr i32 %a_39, 4
  %n_41 = and i32 %a_39, 15
  %a_42 = add i32 %rowbase, %r_40
  %a_43 = add i32 0, %n_41
  %c_44 = icmp ult i32 %a_42, %p0
  %c_45 = icmp ult i32 %a_43, %p1
  %v_46 = and i1 %c_44, %c_45
  br i1 %v_46, label %ld_47, label %ldj_48
ld_47:
  %z_49 = zext i32 %a_42 to i64
  %z_50 = zext i32 %a_43 to i64
  %g_51 = mul i64 %bz64, %m64
  %g_52 = add i64 %g_51, %z_49
  %g_53 = mul i64 %g_52, %k64
  %g_54 = add i64 %g_53, %z_50
  %gp_55 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_54
  %lb_56 = load i32, ptr addrspace(1) %gp_55, align 4
  br label %ldj_48
ldj_48:
  %vb_57 = phi i32 [ 0, %ldj_29 ], [ %lb_56, %ld_47 ]
  %a_58 = add i32 %tid, 384
  %r_59 = lshr i32 %a_58, 4
  %n_60 = and i32 %a_58, 15
  %a_61 = add i32 %rowbase, %r_59
  %a_62 = add i32 0, %n_60
  %c_63 = icmp ult i32 %a_61, %p0
  %c_64 = icmp ult i32 %a_62, %p1
  %v_65 = and i1 %c_63, %c_64
  br i1 %v_65, label %ld_66, label %ldj_67
ld_66:
  %z_68 = zext i32 %a_61 to i64
  %z_69 = zext i32 %a_62 to i64
  %g_70 = mul i64 %bz64, %m64
  %g_71 = add i64 %g_70, %z_68
  %g_72 = mul i64 %g_71, %k64
  %g_73 = add i64 %g_72, %z_69
  %gp_74 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_73
  %lb_75 = load i32, ptr addrspace(1) %gp_74, align 4
  br label %ldj_67
ldj_67:
  %vb_76 = phi i32 [ 0, %ldj_48 ], [ %lb_75, %ld_66 ]
  %a_77 = add i32 %tid, 0
  %r_78 = lshr i32 %a_77, 5
  %n_79 = and i32 %a_77, 31
  %a_80 = add i32 0, %r_78
  %a_81 = add i32 %colbase, %n_79
  %c_82 = icmp ult i32 %a_80, %p1
  %c_83 = icmp ult i32 %a_81, %p2
  %v_84 = and i1 %c_82, %c_83
  br i1 %v_84, label %ld_85, label %ldj_86
ld_85:
  %z_87 = zext i32 %a_80 to i64
  %z_88 = zext i32 %a_81 to i64
  %g_89 = mul i64 %bz64, %k64
  %g_90 = add i64 %g_89, %z_87
  %g_91 = mul i64 %g_90, %n64
  %g_92 = add i64 %g_91, %z_88
  %gp_93 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_92
  %lb_94 = load i32, ptr addrspace(1) %gp_93, align 4
  br label %ldj_86
ldj_86:
  %vb_95 = phi i32 [ 0, %ldj_67 ], [ %lb_94, %ld_85 ]
  %a_96 = add i32 %tid, 128
  %r_97 = lshr i32 %a_96, 5
  %n_98 = and i32 %a_96, 31
  %a_99 = add i32 0, %r_97
  %a_100 = add i32 %colbase, %n_98
  %c_101 = icmp ult i32 %a_99, %p1
  %c_102 = icmp ult i32 %a_100, %p2
  %v_103 = and i1 %c_101, %c_102
  br i1 %v_103, label %ld_104, label %ldj_105
ld_104:
  %z_106 = zext i32 %a_99 to i64
  %z_107 = zext i32 %a_100 to i64
  %g_108 = mul i64 %bz64, %k64
  %g_109 = add i64 %g_108, %z_106
  %g_110 = mul i64 %g_109, %n64
  %g_111 = add i64 %g_110, %z_107
  %gp_112 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_111
  %lb_113 = load i32, ptr addrspace(1) %gp_112, align 4
  br label %ldj_105
ldj_105:
  %vb_114 = phi i32 [ 0, %ldj_86 ], [ %lb_113, %ld_104 ]
  %a_115 = add i32 %tid, 256
  %r_116 = lshr i32 %a_115, 5
  %n_117 = and i32 %a_115, 31
  %a_118 = add i32 0, %r_116
  %a_119 = add i32 %colbase, %n_117
  %c_120 = icmp ult i32 %a_118, %p1
  %c_121 = icmp ult i32 %a_119, %p2
  %v_122 = and i1 %c_120, %c_121
  br i1 %v_122, label %ld_123, label %ldj_124
ld_123:
  %z_125 = zext i32 %a_118 to i64
  %z_126 = zext i32 %a_119 to i64
  %g_127 = mul i64 %bz64, %k64
  %g_128 = add i64 %g_127, %z_125
  %g_129 = mul i64 %g_128, %n64
  %g_130 = add i64 %g_129, %z_126
  %gp_131 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_130
  %lb_132 = load i32, ptr addrspace(1) %gp_131, align 4
  br label %ldj_124
ldj_124:
  %vb_133 = phi i32 [ 0, %ldj_105 ], [ %lb_132, %ld_123 ]
  %a_134 = add i32 %tid, 384
  %r_135 = lshr i32 %a_134, 5
  %n_136 = and i32 %a_134, 31
  %a_137 = add i32 0, %r_135
  %a_138 = add i32 %colbase, %n_136
  %c_139 = icmp ult i32 %a_137, %p1
  %c_140 = icmp ult i32 %a_138, %p2
  %v_141 = and i1 %c_139, %c_140
  br i1 %v_141, label %ld_142, label %ldj_143
ld_142:
  %z_144 = zext i32 %a_137 to i64
  %z_145 = zext i32 %a_138 to i64
  %g_146 = mul i64 %bz64, %k64
  %g_147 = add i64 %g_146, %z_144
  %g_148 = mul i64 %g_147, %n64
  %g_149 = add i64 %g_148, %z_145
  %gp_150 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_149
  %lb_151 = load i32, ptr addrspace(1) %gp_150, align 4
  br label %ldj_143
ldj_143:
  %vb_152 = phi i32 [ 0, %ldj_124 ], [ %lb_151, %ld_142 ]
  %xf_153 = bitcast i32 %vb_19 to float
  %xh_154 = fptrunc float %xf_153 to half
  %xi_155 = bitcast half %xh_154 to i16
  %xe_156 = and i16 %xi_155, 31744
  %xb_157 = icmp eq i16 %xe_156, 31744
  %z_158 = zext i32 %a_4 to i64
  %k_159 = add i64 %bzm, %z_158
  %k_160 = mul i64 %k_159, %n64
  %k_161 = trunc i64 %k_160 to i32
  %fl_162 = icmp ult i32 %k_161, -1
  %fm_163 = select i1 %fl_162, i32 %k_161, i32 -1
  %fk_164 = select i1 %xb_157, i32 %fm_163, i32 -1
  %xs_165 = select i1 %xb_157, i16 0, i16 %xi_155
  %r_166 = lshr i32 %n_3, 4
  %m_167 = mul i32 %r_166, 264
  %n_168 = and i32 %n_3, 15
  %r_169 = lshr i32 %n_168, 1
  %n_170 = and i32 %n_168, 1
  %r_171 = lshr i32 %r_2, 2
  %n_172 = and i32 %r_171, 7
  %n_173 = and i32 %n_172, 1
  %s_174 = shl i32 %n_173, 2
  %r_175 = lshr i32 %n_172, 1
  %sw_176 = or i32 %s_174, %r_175
  %sx_177 = xor i32 %r_169, %sw_176
  %m_178 = mul i32 %r_2, 8
  %a_179 = add i32 %m_167, %m_178
  %a_180 = add i32 %a_179, %sx_177
  %s_181 = shl i32 %a_180, 1
  %a_182 = add i32 %s_181, %n_170
  %m_183 = mul i32 0, 528
  %a_184 = add i32 %a_182, %m_183
  %a_185 = add i32 %a_184, 0
  %xp_186 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_185
  store i16 %xs_165, ptr addrspace(3) %xp_186, align 2
  %xf_187 = bitcast i32 %vb_38 to float
  %xh_188 = fptrunc float %xf_187 to half
  %xi_189 = bitcast half %xh_188 to i16
  %xe_190 = and i16 %xi_189, 31744
  %xb_191 = icmp eq i16 %xe_190, 31744
  %z_192 = zext i32 %a_23 to i64
  %k_193 = add i64 %bzm, %z_192
  %k_194 = mul i64 %k_193, %n64
  %k_195 = trunc i64 %k_194 to i32
  %fl_196 = icmp ult i32 %k_195, %fk_164
  %fm_197 = select i1 %fl_196, i32 %k_195, i32 %fk_164
  %fk_198 = select i1 %xb_191, i32 %fm_197, i32 %fk_164
  %xs_199 = select i1 %xb_191, i16 0, i16 %xi_189
  %r_200 = lshr i32 %n_22, 4
  %m_201 = mul i32 %r_200, 264
  %n_202 = and i32 %n_22, 15
  %r_203 = lshr i32 %n_202, 1
  %n_204 = and i32 %n_202, 1
  %r_205 = lshr i32 %r_21, 2
  %n_206 = and i32 %r_205, 7
  %n_207 = and i32 %n_206, 1
  %s_208 = shl i32 %n_207, 2
  %r_209 = lshr i32 %n_206, 1
  %sw_210 = or i32 %s_208, %r_209
  %sx_211 = xor i32 %r_203, %sw_210
  %m_212 = mul i32 %r_21, 8
  %a_213 = add i32 %m_201, %m_212
  %a_214 = add i32 %a_213, %sx_211
  %s_215 = shl i32 %a_214, 1
  %a_216 = add i32 %s_215, %n_204
  %m_217 = mul i32 0, 528
  %a_218 = add i32 %a_216, %m_217
  %a_219 = add i32 %a_218, 0
  %xp_220 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_219
  store i16 %xs_199, ptr addrspace(3) %xp_220, align 2
  %xf_221 = bitcast i32 %vb_57 to float
  %xh_222 = fptrunc float %xf_221 to half
  %xi_223 = bitcast half %xh_222 to i16
  %xe_224 = and i16 %xi_223, 31744
  %xb_225 = icmp eq i16 %xe_224, 31744
  %z_226 = zext i32 %a_42 to i64
  %k_227 = add i64 %bzm, %z_226
  %k_228 = mul i64 %k_227, %n64
  %k_229 = trunc i64 %k_228 to i32
  %fl_230 = icmp ult i32 %k_229, %fk_198
  %fm_231 = select i1 %fl_230, i32 %k_229, i32 %fk_198
  %fk_232 = select i1 %xb_225, i32 %fm_231, i32 %fk_198
  %xs_233 = select i1 %xb_225, i16 0, i16 %xi_223
  %r_234 = lshr i32 %n_41, 4
  %m_235 = mul i32 %r_234, 264
  %n_236 = and i32 %n_41, 15
  %r_237 = lshr i32 %n_236, 1
  %n_238 = and i32 %n_236, 1
  %r_239 = lshr i32 %r_40, 2
  %n_240 = and i32 %r_239, 7
  %n_241 = and i32 %n_240, 1
  %s_242 = shl i32 %n_241, 2
  %r_243 = lshr i32 %n_240, 1
  %sw_244 = or i32 %s_242, %r_243
  %sx_245 = xor i32 %r_237, %sw_244
  %m_246 = mul i32 %r_40, 8
  %a_247 = add i32 %m_235, %m_246
  %a_248 = add i32 %a_247, %sx_245
  %s_249 = shl i32 %a_248, 1
  %a_250 = add i32 %s_249, %n_238
  %m_251 = mul i32 0, 528
  %a_252 = add i32 %a_250, %m_251
  %a_253 = add i32 %a_252, 0
  %xp_254 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_253
  store i16 %xs_233, ptr addrspace(3) %xp_254, align 2
  %xf_255 = bitcast i32 %vb_76 to float
  %xh_256 = fptrunc float %xf_255 to half
  %xi_257 = bitcast half %xh_256 to i16
  %xe_258 = and i16 %xi_257, 31744
  %xb_259 = icmp eq i16 %xe_258, 31744
  %z_260 = zext i32 %a_61 to i64
  %k_261 = add i64 %bzm, %z_260
  %k_262 = mul i64 %k_261, %n64
  %k_263 = trunc i64 %k_262 to i32
  %fl_264 = icmp ult i32 %k_263, %fk_232
  %fm_265 = select i1 %fl_264, i32 %k_263, i32 %fk_232
  %fk_266 = select i1 %xb_259, i32 %fm_265, i32 %fk_232
  %xs_267 = select i1 %xb_259, i16 0, i16 %xi_257
  %r_268 = lshr i32 %n_60, 4
  %m_269 = mul i32 %r_268, 264
  %n_270 = and i32 %n_60, 15
  %r_271 = lshr i32 %n_270, 1
  %n_272 = and i32 %n_270, 1
  %r_273 = lshr i32 %r_59, 2
  %n_274 = and i32 %r_273, 7
  %n_275 = and i32 %n_274, 1
  %s_276 = shl i32 %n_275, 2
  %r_277 = lshr i32 %n_274, 1
  %sw_278 = or i32 %s_276, %r_277
  %sx_279 = xor i32 %r_271, %sw_278
  %m_280 = mul i32 %r_59, 8
  %a_281 = add i32 %m_269, %m_280
  %a_282 = add i32 %a_281, %sx_279
  %s_283 = shl i32 %a_282, 1
  %a_284 = add i32 %s_283, %n_272
  %m_285 = mul i32 0, 528
  %a_286 = add i32 %a_284, %m_285
  %a_287 = add i32 %a_286, 0
  %xp_288 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_287
  store i16 %xs_267, ptr addrspace(3) %xp_288, align 2
  %xf_289 = bitcast i32 %vb_95 to float
  %xh_290 = fptrunc float %xf_289 to half
  %xi_291 = bitcast half %xh_290 to i16
  %xe_292 = and i16 %xi_291, 31744
  %xb_293 = icmp eq i16 %xe_292, 31744
  %z_294 = zext i32 %a_81 to i64
  %k_295 = add i64 %bzmn, %z_294
  %k_296 = trunc i64 %k_295 to i32
  %fl_297 = icmp ult i32 %k_296, %fk_266
  %fm_298 = select i1 %fl_297, i32 %k_296, i32 %fk_266
  %fk_299 = select i1 %xb_293, i32 %fm_298, i32 %fk_266
  %xs_300 = select i1 %xb_293, i16 0, i16 %xi_291
  %r_301 = lshr i32 %r_78, 4
  %m_302 = mul i32 %r_301, 264
  %n_303 = and i32 %r_78, 15
  %r_304 = lshr i32 %n_303, 1
  %n_305 = and i32 %n_303, 1
  %r_306 = lshr i32 %n_79, 2
  %n_307 = and i32 %r_306, 7
  %n_308 = and i32 %n_307, 1
  %s_309 = shl i32 %n_308, 2
  %r_310 = lshr i32 %n_307, 1
  %sw_311 = or i32 %s_309, %r_310
  %sx_312 = xor i32 %r_304, %sw_311
  %m_313 = mul i32 %n_79, 8
  %a_314 = add i32 %m_302, %m_313
  %a_315 = add i32 %a_314, %sx_312
  %s_316 = shl i32 %a_315, 1
  %a_317 = add i32 %s_316, %n_305
  %m_318 = mul i32 0, 528
  %a_319 = add i32 %a_317, %m_318
  %a_320 = add i32 %a_319, 1056
  %xp_321 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_320
  store i16 %xs_300, ptr addrspace(3) %xp_321, align 2
  %xf_322 = bitcast i32 %vb_114 to float
  %xh_323 = fptrunc float %xf_322 to half
  %xi_324 = bitcast half %xh_323 to i16
  %xe_325 = and i16 %xi_324, 31744
  %xb_326 = icmp eq i16 %xe_325, 31744
  %z_327 = zext i32 %a_100 to i64
  %k_328 = add i64 %bzmn, %z_327
  %k_329 = trunc i64 %k_328 to i32
  %fl_330 = icmp ult i32 %k_329, %fk_299
  %fm_331 = select i1 %fl_330, i32 %k_329, i32 %fk_299
  %fk_332 = select i1 %xb_326, i32 %fm_331, i32 %fk_299
  %xs_333 = select i1 %xb_326, i16 0, i16 %xi_324
  %r_334 = lshr i32 %r_97, 4
  %m_335 = mul i32 %r_334, 264
  %n_336 = and i32 %r_97, 15
  %r_337 = lshr i32 %n_336, 1
  %n_338 = and i32 %n_336, 1
  %r_339 = lshr i32 %n_98, 2
  %n_340 = and i32 %r_339, 7
  %n_341 = and i32 %n_340, 1
  %s_342 = shl i32 %n_341, 2
  %r_343 = lshr i32 %n_340, 1
  %sw_344 = or i32 %s_342, %r_343
  %sx_345 = xor i32 %r_337, %sw_344
  %m_346 = mul i32 %n_98, 8
  %a_347 = add i32 %m_335, %m_346
  %a_348 = add i32 %a_347, %sx_345
  %s_349 = shl i32 %a_348, 1
  %a_350 = add i32 %s_349, %n_338
  %m_351 = mul i32 0, 528
  %a_352 = add i32 %a_350, %m_351
  %a_353 = add i32 %a_352, 1056
  %xp_354 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_353
  store i16 %xs_333, ptr addrspace(3) %xp_354, align 2
  %xf_355 = bitcast i32 %vb_133 to float
  %xh_356 = fptrunc float %xf_355 to half
  %xi_357 = bitcast half %xh_356 to i16
  %xe_358 = and i16 %xi_357, 31744
  %xb_359 = icmp eq i16 %xe_358, 31744
  %z_360 = zext i32 %a_119 to i64
  %k_361 = add i64 %bzmn, %z_360
  %k_362 = trunc i64 %k_361 to i32
  %fl_363 = icmp ult i32 %k_362, %fk_332
  %fm_364 = select i1 %fl_363, i32 %k_362, i32 %fk_332
  %fk_365 = select i1 %xb_359, i32 %fm_364, i32 %fk_332
  %xs_366 = select i1 %xb_359, i16 0, i16 %xi_357
  %r_367 = lshr i32 %r_116, 4
  %m_368 = mul i32 %r_367, 264
  %n_369 = and i32 %r_116, 15
  %r_370 = lshr i32 %n_369, 1
  %n_371 = and i32 %n_369, 1
  %r_372 = lshr i32 %n_117, 2
  %n_373 = and i32 %r_372, 7
  %n_374 = and i32 %n_373, 1
  %s_375 = shl i32 %n_374, 2
  %r_376 = lshr i32 %n_373, 1
  %sw_377 = or i32 %s_375, %r_376
  %sx_378 = xor i32 %r_370, %sw_377
  %m_379 = mul i32 %n_117, 8
  %a_380 = add i32 %m_368, %m_379
  %a_381 = add i32 %a_380, %sx_378
  %s_382 = shl i32 %a_381, 1
  %a_383 = add i32 %s_382, %n_371
  %m_384 = mul i32 0, 528
  %a_385 = add i32 %a_383, %m_384
  %a_386 = add i32 %a_385, 1056
  %xp_387 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_386
  store i16 %xs_366, ptr addrspace(3) %xp_387, align 2
  %xf_388 = bitcast i32 %vb_152 to float
  %xh_389 = fptrunc float %xf_388 to half
  %xi_390 = bitcast half %xh_389 to i16
  %xe_391 = and i16 %xi_390, 31744
  %xb_392 = icmp eq i16 %xe_391, 31744
  %z_393 = zext i32 %a_138 to i64
  %k_394 = add i64 %bzmn, %z_393
  %k_395 = trunc i64 %k_394 to i32
  %fl_396 = icmp ult i32 %k_395, %fk_365
  %fm_397 = select i1 %fl_396, i32 %k_395, i32 %fk_365
  %fk_398 = select i1 %xb_392, i32 %fm_397, i32 %fk_365
  %xs_399 = select i1 %xb_392, i16 0, i16 %xi_390
  %r_400 = lshr i32 %r_135, 4
  %m_401 = mul i32 %r_400, 264
  %n_402 = and i32 %r_135, 15
  %r_403 = lshr i32 %n_402, 1
  %n_404 = and i32 %n_402, 1
  %r_405 = lshr i32 %n_136, 2
  %n_406 = and i32 %r_405, 7
  %n_407 = and i32 %n_406, 1
  %s_408 = shl i32 %n_407, 2
  %r_409 = lshr i32 %n_406, 1
  %sw_410 = or i32 %s_408, %r_409
  %sx_411 = xor i32 %r_403, %sw_410
  %m_412 = mul i32 %n_136, 8
  %a_413 = add i32 %m_401, %m_412
  %a_414 = add i32 %a_413, %sx_411
  %s_415 = shl i32 %a_414, 1
  %a_416 = add i32 %s_415, %n_404
  %m_417 = mul i32 0, 528
  %a_418 = add i32 %a_416, %m_417
  %a_419 = add i32 %a_418, 1056
  %xp_420 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_419
  store i16 %xs_399, ptr addrspace(3) %xp_420, align 2
  br label %loop
loop:
  %kb = phi i32 [ 0, %ldj_143 ], [ %kbnext, %ldj_563 ]
  %fkp = phi i32 [ %fk_398, %ldj_143 ], [ %fk_954, %ldj_563 ]
  %acc0_0_0 = phi float [ 0.0, %ldj_143 ], [ %ma_694, %ldj_563 ]
  %acc0_0_1 = phi float [ 0.0, %ldj_143 ], [ %ma_695, %ldj_563 ]
  %acc0_0_2 = phi float [ 0.0, %ldj_143 ], [ %ma_696, %ldj_563 ]
  %acc0_0_3 = phi float [ 0.0, %ldj_143 ], [ %ma_697, %ldj_563 ]
  %acc0_1_0 = phi float [ 0.0, %ldj_143 ], [ %ma_705, %ldj_563 ]
  %acc0_1_1 = phi float [ 0.0, %ldj_143 ], [ %ma_706, %ldj_563 ]
  %acc0_1_2 = phi float [ 0.0, %ldj_143 ], [ %ma_707, %ldj_563 ]
  %acc0_1_3 = phi float [ 0.0, %ldj_143 ], [ %ma_708, %ldj_563 ]
  %tok = call token @llvm.experimental.convergence.loop() [ "convergencectrl"(token %conv) ]
  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ "convergencectrl"(token %tok) ]
  %stage = and i32 %kb, 1
  %nstage = xor i32 %stage, 1
  %kbnext = add i32 %kb, 1
  %nextbase = mul i32 %kbnext, 16
  %more = icmp ult i32 %kbnext, %kblocks
  %a_421 = add i32 %tid, 0
  %r_422 = lshr i32 %a_421, 4
  %n_423 = and i32 %a_421, 15
  %a_424 = add i32 %rowbase, %r_422
  %a_425 = add i32 %nextbase, %n_423
  %c_426 = icmp ult i32 %a_424, %p0
  %c_427 = icmp ult i32 %a_425, %p1
  %v_428 = and i1 %c_426, %c_427
  br i1 %v_428, label %ld_429, label %ldj_430
ld_429:
  %z_431 = zext i32 %a_424 to i64
  %z_432 = zext i32 %a_425 to i64
  %g_433 = mul i64 %bz64, %m64
  %g_434 = add i64 %g_433, %z_431
  %g_435 = mul i64 %g_434, %k64
  %g_436 = add i64 %g_435, %z_432
  %gp_437 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_436
  %lb_438 = load i32, ptr addrspace(1) %gp_437, align 4
  br label %ldj_430
ldj_430:
  %vb_439 = phi i32 [ 0, %loop ], [ %lb_438, %ld_429 ]
  %a_440 = add i32 %tid, 128
  %r_441 = lshr i32 %a_440, 4
  %n_442 = and i32 %a_440, 15
  %a_443 = add i32 %rowbase, %r_441
  %a_444 = add i32 %nextbase, %n_442
  %c_445 = icmp ult i32 %a_443, %p0
  %c_446 = icmp ult i32 %a_444, %p1
  %v_447 = and i1 %c_445, %c_446
  br i1 %v_447, label %ld_448, label %ldj_449
ld_448:
  %z_450 = zext i32 %a_443 to i64
  %z_451 = zext i32 %a_444 to i64
  %g_452 = mul i64 %bz64, %m64
  %g_453 = add i64 %g_452, %z_450
  %g_454 = mul i64 %g_453, %k64
  %g_455 = add i64 %g_454, %z_451
  %gp_456 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_455
  %lb_457 = load i32, ptr addrspace(1) %gp_456, align 4
  br label %ldj_449
ldj_449:
  %vb_458 = phi i32 [ 0, %ldj_430 ], [ %lb_457, %ld_448 ]
  %a_459 = add i32 %tid, 256
  %r_460 = lshr i32 %a_459, 4
  %n_461 = and i32 %a_459, 15
  %a_462 = add i32 %rowbase, %r_460
  %a_463 = add i32 %nextbase, %n_461
  %c_464 = icmp ult i32 %a_462, %p0
  %c_465 = icmp ult i32 %a_463, %p1
  %v_466 = and i1 %c_464, %c_465
  br i1 %v_466, label %ld_467, label %ldj_468
ld_467:
  %z_469 = zext i32 %a_462 to i64
  %z_470 = zext i32 %a_463 to i64
  %g_471 = mul i64 %bz64, %m64
  %g_472 = add i64 %g_471, %z_469
  %g_473 = mul i64 %g_472, %k64
  %g_474 = add i64 %g_473, %z_470
  %gp_475 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_474
  %lb_476 = load i32, ptr addrspace(1) %gp_475, align 4
  br label %ldj_468
ldj_468:
  %vb_477 = phi i32 [ 0, %ldj_449 ], [ %lb_476, %ld_467 ]
  %a_478 = add i32 %tid, 384
  %r_479 = lshr i32 %a_478, 4
  %n_480 = and i32 %a_478, 15
  %a_481 = add i32 %rowbase, %r_479
  %a_482 = add i32 %nextbase, %n_480
  %c_483 = icmp ult i32 %a_481, %p0
  %c_484 = icmp ult i32 %a_482, %p1
  %v_485 = and i1 %c_483, %c_484
  br i1 %v_485, label %ld_486, label %ldj_487
ld_486:
  %z_488 = zext i32 %a_481 to i64
  %z_489 = zext i32 %a_482 to i64
  %g_490 = mul i64 %bz64, %m64
  %g_491 = add i64 %g_490, %z_488
  %g_492 = mul i64 %g_491, %k64
  %g_493 = add i64 %g_492, %z_489
  %gp_494 = getelementptr i32, ptr addrspace(1) %b0, i64 %g_493
  %lb_495 = load i32, ptr addrspace(1) %gp_494, align 4
  br label %ldj_487
ldj_487:
  %vb_496 = phi i32 [ 0, %ldj_468 ], [ %lb_495, %ld_486 ]
  %a_497 = add i32 %tid, 0
  %r_498 = lshr i32 %a_497, 5
  %n_499 = and i32 %a_497, 31
  %a_500 = add i32 %nextbase, %r_498
  %a_501 = add i32 %colbase, %n_499
  %c_502 = icmp ult i32 %a_500, %p1
  %c_503 = icmp ult i32 %a_501, %p2
  %v_504 = and i1 %c_502, %c_503
  br i1 %v_504, label %ld_505, label %ldj_506
ld_505:
  %z_507 = zext i32 %a_500 to i64
  %z_508 = zext i32 %a_501 to i64
  %g_509 = mul i64 %bz64, %k64
  %g_510 = add i64 %g_509, %z_507
  %g_511 = mul i64 %g_510, %n64
  %g_512 = add i64 %g_511, %z_508
  %gp_513 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_512
  %lb_514 = load i32, ptr addrspace(1) %gp_513, align 4
  br label %ldj_506
ldj_506:
  %vb_515 = phi i32 [ 0, %ldj_487 ], [ %lb_514, %ld_505 ]
  %a_516 = add i32 %tid, 128
  %r_517 = lshr i32 %a_516, 5
  %n_518 = and i32 %a_516, 31
  %a_519 = add i32 %nextbase, %r_517
  %a_520 = add i32 %colbase, %n_518
  %c_521 = icmp ult i32 %a_519, %p1
  %c_522 = icmp ult i32 %a_520, %p2
  %v_523 = and i1 %c_521, %c_522
  br i1 %v_523, label %ld_524, label %ldj_525
ld_524:
  %z_526 = zext i32 %a_519 to i64
  %z_527 = zext i32 %a_520 to i64
  %g_528 = mul i64 %bz64, %k64
  %g_529 = add i64 %g_528, %z_526
  %g_530 = mul i64 %g_529, %n64
  %g_531 = add i64 %g_530, %z_527
  %gp_532 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_531
  %lb_533 = load i32, ptr addrspace(1) %gp_532, align 4
  br label %ldj_525
ldj_525:
  %vb_534 = phi i32 [ 0, %ldj_506 ], [ %lb_533, %ld_524 ]
  %a_535 = add i32 %tid, 256
  %r_536 = lshr i32 %a_535, 5
  %n_537 = and i32 %a_535, 31
  %a_538 = add i32 %nextbase, %r_536
  %a_539 = add i32 %colbase, %n_537
  %c_540 = icmp ult i32 %a_538, %p1
  %c_541 = icmp ult i32 %a_539, %p2
  %v_542 = and i1 %c_540, %c_541
  br i1 %v_542, label %ld_543, label %ldj_544
ld_543:
  %z_545 = zext i32 %a_538 to i64
  %z_546 = zext i32 %a_539 to i64
  %g_547 = mul i64 %bz64, %k64
  %g_548 = add i64 %g_547, %z_545
  %g_549 = mul i64 %g_548, %n64
  %g_550 = add i64 %g_549, %z_546
  %gp_551 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_550
  %lb_552 = load i32, ptr addrspace(1) %gp_551, align 4
  br label %ldj_544
ldj_544:
  %vb_553 = phi i32 [ 0, %ldj_525 ], [ %lb_552, %ld_543 ]
  %a_554 = add i32 %tid, 384
  %r_555 = lshr i32 %a_554, 5
  %n_556 = and i32 %a_554, 31
  %a_557 = add i32 %nextbase, %r_555
  %a_558 = add i32 %colbase, %n_556
  %c_559 = icmp ult i32 %a_557, %p1
  %c_560 = icmp ult i32 %a_558, %p2
  %v_561 = and i1 %c_559, %c_560
  br i1 %v_561, label %ld_562, label %ldj_563
ld_562:
  %z_564 = zext i32 %a_557 to i64
  %z_565 = zext i32 %a_558 to i64
  %g_566 = mul i64 %bz64, %k64
  %g_567 = add i64 %g_566, %z_564
  %g_568 = mul i64 %g_567, %n64
  %g_569 = add i64 %g_568, %z_565
  %gp_570 = getelementptr i32, ptr addrspace(1) %b1, i64 %g_569
  %lb_571 = load i32, ptr addrspace(1) %gp_570, align 4
  br label %ldj_563
ldj_563:
  %vb_572 = phi i32 [ 0, %ldj_544 ], [ %lb_571, %ld_562 ]
  %m_573 = mul i32 %stage, 264
  %m_574 = mul i32 %stage, 264
  %a_575 = add i32 %m_574, 528
  %a_576 = add i32 %wyoff, 0
  %a_577 = add i32 %a_576, %g
  %a_578 = add i32 %a_577, 8
  %r_579 = lshr i32 %a_577, 2
  %n_580 = and i32 %r_579, 7
  %n_581 = and i32 %n_580, 1
  %s_582 = shl i32 %n_581, 2
  %r_583 = lshr i32 %n_580, 1
  %sw_584 = or i32 %s_582, %r_583
  %sx_585 = xor i32 %t, %sw_584
  %m_586 = mul i32 %a_577, 8
  %a_587 = add i32 %m_586, %sx_585
  %a_588 = add i32 %a_587, 0
  %a_589 = add i32 %a_588, %m_573
  %wp_590 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_589
  %fw_591 = load i32, ptr addrspace(3) %wp_590, align 4
  %r_592 = lshr i32 %a_578, 2
  %n_593 = and i32 %r_592, 7
  %n_594 = and i32 %n_593, 1
  %s_595 = shl i32 %n_594, 2
  %r_596 = lshr i32 %n_593, 1
  %sw_597 = or i32 %s_595, %r_596
  %sx_598 = xor i32 %t, %sw_597
  %m_599 = mul i32 %a_578, 8
  %a_600 = add i32 %m_599, %sx_598
  %a_601 = add i32 %a_600, 0
  %a_602 = add i32 %a_601, %m_573
  %wp_603 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_602
  %fw_604 = load i32, ptr addrspace(3) %wp_603, align 4
  %r_605 = lshr i32 %a_577, 2
  %n_606 = and i32 %r_605, 7
  %n_607 = and i32 %n_606, 1
  %s_608 = shl i32 %n_607, 2
  %r_609 = lshr i32 %n_606, 1
  %sw_610 = or i32 %s_608, %r_609
  %sx_611 = xor i32 %t4, %sw_610
  %m_612 = mul i32 %a_577, 8
  %a_613 = add i32 %m_612, %sx_611
  %a_614 = add i32 %a_613, 0
  %a_615 = add i32 %a_614, %m_573
  %wp_616 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_615
  %fw_617 = load i32, ptr addrspace(3) %wp_616, align 4
  %r_618 = lshr i32 %a_578, 2
  %n_619 = and i32 %r_618, 7
  %n_620 = and i32 %n_619, 1
  %s_621 = shl i32 %n_620, 2
  %r_622 = lshr i32 %n_619, 1
  %sw_623 = or i32 %s_621, %r_622
  %sx_624 = xor i32 %t4, %sw_623
  %m_625 = mul i32 %a_578, 8
  %a_626 = add i32 %m_625, %sx_624
  %a_627 = add i32 %a_626, 0
  %a_628 = add i32 %a_627, %m_573
  %wp_629 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_628
  %fw_630 = load i32, ptr addrspace(3) %wp_629, align 4
  %a_631 = add i32 %wxoff, 0
  %a_632 = add i32 %a_631, %g
  %r_633 = lshr i32 %a_632, 2
  %n_634 = and i32 %r_633, 7
  %n_635 = and i32 %n_634, 1
  %s_636 = shl i32 %n_635, 2
  %r_637 = lshr i32 %n_634, 1
  %sw_638 = or i32 %s_636, %r_637
  %sx_639 = xor i32 %t, %sw_638
  %m_640 = mul i32 %a_632, 8
  %a_641 = add i32 %m_640, %sx_639
  %a_642 = add i32 %a_641, 0
  %a_643 = add i32 %a_642, %a_575
  %wp_644 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_643
  %fw_645 = load i32, ptr addrspace(3) %wp_644, align 4
  %r_646 = lshr i32 %a_632, 2
  %n_647 = and i32 %r_646, 7
  %n_648 = and i32 %n_647, 1
  %s_649 = shl i32 %n_648, 2
  %r_650 = lshr i32 %n_647, 1
  %sw_651 = or i32 %s_649, %r_650
  %sx_652 = xor i32 %t4, %sw_651
  %m_653 = mul i32 %a_632, 8
  %a_654 = add i32 %m_653, %sx_652
  %a_655 = add i32 %a_654, 0
  %a_656 = add i32 %a_655, %a_575
  %wp_657 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_656
  %fw_658 = load i32, ptr addrspace(3) %wp_657, align 4
  %a_659 = add i32 %wxoff, 8
  %a_660 = add i32 %a_659, %g
  %r_661 = lshr i32 %a_660, 2
  %n_662 = and i32 %r_661, 7
  %n_663 = and i32 %n_662, 1
  %s_664 = shl i32 %n_663, 2
  %r_665 = lshr i32 %n_662, 1
  %sw_666 = or i32 %s_664, %r_665
  %sx_667 = xor i32 %t, %sw_666
  %m_668 = mul i32 %a_660, 8
  %a_669 = add i32 %m_668, %sx_667
  %a_670 = add i32 %a_669, 0
  %a_671 = add i32 %a_670, %a_575
  %wp_672 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_671
  %fw_673 = load i32, ptr addrspace(3) %wp_672, align 4
  %r_674 = lshr i32 %a_660, 2
  %n_675 = and i32 %r_674, 7
  %n_676 = and i32 %n_675, 1
  %s_677 = shl i32 %n_676, 2
  %r_678 = lshr i32 %n_675, 1
  %sw_679 = or i32 %s_677, %r_678
  %sx_680 = xor i32 %t4, %sw_679
  %m_681 = mul i32 %a_660, 8
  %a_682 = add i32 %m_681, %sx_680
  %a_683 = add i32 %a_682, 0
  %a_684 = add i32 %a_683, %a_575
  %wp_685 = getelementptr i32, ptr addrspace(3) @sh, i32 %a_684
  %fw_686 = load i32, ptr addrspace(3) %wp_685, align 4
  %hv_687 = bitcast i32 %fw_591 to <2 x half>
  %hv_688 = bitcast i32 %fw_604 to <2 x half>
  %hv_689 = bitcast i32 %fw_617 to <2 x half>
  %hv_690 = bitcast i32 %fw_630 to <2 x half>
  %hv_691 = bitcast i32 %fw_645 to <2 x half>
  %hv_692 = bitcast i32 %fw_658 to <2 x half>
  %mr_693 = call { float, float, float, float } @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(<2 x half> %hv_687, <2 x half> %hv_688, <2 x half> %hv_689, <2 x half> %hv_690, <2 x half> %hv_691, <2 x half> %hv_692, float %acc0_0_0, float %acc0_0_1, float %acc0_0_2, float %acc0_0_3) [ "convergencectrl"(token %tok) ]
  %ma_694 = extractvalue { float, float, float, float } %mr_693, 0
  %ma_695 = extractvalue { float, float, float, float } %mr_693, 1
  %ma_696 = extractvalue { float, float, float, float } %mr_693, 2
  %ma_697 = extractvalue { float, float, float, float } %mr_693, 3
  %hv_698 = bitcast i32 %fw_591 to <2 x half>
  %hv_699 = bitcast i32 %fw_604 to <2 x half>
  %hv_700 = bitcast i32 %fw_617 to <2 x half>
  %hv_701 = bitcast i32 %fw_630 to <2 x half>
  %hv_702 = bitcast i32 %fw_673 to <2 x half>
  %hv_703 = bitcast i32 %fw_686 to <2 x half>
  %mr_704 = call { float, float, float, float } @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(<2 x half> %hv_698, <2 x half> %hv_699, <2 x half> %hv_700, <2 x half> %hv_701, <2 x half> %hv_702, <2 x half> %hv_703, float %acc0_1_0, float %acc0_1_1, float %acc0_1_2, float %acc0_1_3) [ "convergencectrl"(token %tok) ]
  %ma_705 = extractvalue { float, float, float, float } %mr_704, 0
  %ma_706 = extractvalue { float, float, float, float } %mr_704, 1
  %ma_707 = extractvalue { float, float, float, float } %mr_704, 2
  %ma_708 = extractvalue { float, float, float, float } %mr_704, 3
  %xf_709 = bitcast i32 %vb_439 to float
  %xh_710 = fptrunc float %xf_709 to half
  %xi_711 = bitcast half %xh_710 to i16
  %xe_712 = and i16 %xi_711, 31744
  %xb_713 = icmp eq i16 %xe_712, 31744
  %z_714 = zext i32 %a_424 to i64
  %k_715 = add i64 %bzm, %z_714
  %k_716 = mul i64 %k_715, %n64
  %k_717 = trunc i64 %k_716 to i32
  %fl_718 = icmp ult i32 %k_717, %fkp
  %fm_719 = select i1 %fl_718, i32 %k_717, i32 %fkp
  %fk_720 = select i1 %xb_713, i32 %fm_719, i32 %fkp
  %xs_721 = select i1 %xb_713, i16 0, i16 %xi_711
  %r_722 = lshr i32 %n_423, 4
  %m_723 = mul i32 %r_722, 264
  %n_724 = and i32 %n_423, 15
  %r_725 = lshr i32 %n_724, 1
  %n_726 = and i32 %n_724, 1
  %r_727 = lshr i32 %r_422, 2
  %n_728 = and i32 %r_727, 7
  %n_729 = and i32 %n_728, 1
  %s_730 = shl i32 %n_729, 2
  %r_731 = lshr i32 %n_728, 1
  %sw_732 = or i32 %s_730, %r_731
  %sx_733 = xor i32 %r_725, %sw_732
  %m_734 = mul i32 %r_422, 8
  %a_735 = add i32 %m_723, %m_734
  %a_736 = add i32 %a_735, %sx_733
  %s_737 = shl i32 %a_736, 1
  %a_738 = add i32 %s_737, %n_726
  %m_739 = mul i32 %nstage, 528
  %a_740 = add i32 %a_738, %m_739
  %a_741 = add i32 %a_740, 0
  %xp_742 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_741
  store i16 %xs_721, ptr addrspace(3) %xp_742, align 2
  %xf_743 = bitcast i32 %vb_458 to float
  %xh_744 = fptrunc float %xf_743 to half
  %xi_745 = bitcast half %xh_744 to i16
  %xe_746 = and i16 %xi_745, 31744
  %xb_747 = icmp eq i16 %xe_746, 31744
  %z_748 = zext i32 %a_443 to i64
  %k_749 = add i64 %bzm, %z_748
  %k_750 = mul i64 %k_749, %n64
  %k_751 = trunc i64 %k_750 to i32
  %fl_752 = icmp ult i32 %k_751, %fk_720
  %fm_753 = select i1 %fl_752, i32 %k_751, i32 %fk_720
  %fk_754 = select i1 %xb_747, i32 %fm_753, i32 %fk_720
  %xs_755 = select i1 %xb_747, i16 0, i16 %xi_745
  %r_756 = lshr i32 %n_442, 4
  %m_757 = mul i32 %r_756, 264
  %n_758 = and i32 %n_442, 15
  %r_759 = lshr i32 %n_758, 1
  %n_760 = and i32 %n_758, 1
  %r_761 = lshr i32 %r_441, 2
  %n_762 = and i32 %r_761, 7
  %n_763 = and i32 %n_762, 1
  %s_764 = shl i32 %n_763, 2
  %r_765 = lshr i32 %n_762, 1
  %sw_766 = or i32 %s_764, %r_765
  %sx_767 = xor i32 %r_759, %sw_766
  %m_768 = mul i32 %r_441, 8
  %a_769 = add i32 %m_757, %m_768
  %a_770 = add i32 %a_769, %sx_767
  %s_771 = shl i32 %a_770, 1
  %a_772 = add i32 %s_771, %n_760
  %m_773 = mul i32 %nstage, 528
  %a_774 = add i32 %a_772, %m_773
  %a_775 = add i32 %a_774, 0
  %xp_776 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_775
  store i16 %xs_755, ptr addrspace(3) %xp_776, align 2
  %xf_777 = bitcast i32 %vb_477 to float
  %xh_778 = fptrunc float %xf_777 to half
  %xi_779 = bitcast half %xh_778 to i16
  %xe_780 = and i16 %xi_779, 31744
  %xb_781 = icmp eq i16 %xe_780, 31744
  %z_782 = zext i32 %a_462 to i64
  %k_783 = add i64 %bzm, %z_782
  %k_784 = mul i64 %k_783, %n64
  %k_785 = trunc i64 %k_784 to i32
  %fl_786 = icmp ult i32 %k_785, %fk_754
  %fm_787 = select i1 %fl_786, i32 %k_785, i32 %fk_754
  %fk_788 = select i1 %xb_781, i32 %fm_787, i32 %fk_754
  %xs_789 = select i1 %xb_781, i16 0, i16 %xi_779
  %r_790 = lshr i32 %n_461, 4
  %m_791 = mul i32 %r_790, 264
  %n_792 = and i32 %n_461, 15
  %r_793 = lshr i32 %n_792, 1
  %n_794 = and i32 %n_792, 1
  %r_795 = lshr i32 %r_460, 2
  %n_796 = and i32 %r_795, 7
  %n_797 = and i32 %n_796, 1
  %s_798 = shl i32 %n_797, 2
  %r_799 = lshr i32 %n_796, 1
  %sw_800 = or i32 %s_798, %r_799
  %sx_801 = xor i32 %r_793, %sw_800
  %m_802 = mul i32 %r_460, 8
  %a_803 = add i32 %m_791, %m_802
  %a_804 = add i32 %a_803, %sx_801
  %s_805 = shl i32 %a_804, 1
  %a_806 = add i32 %s_805, %n_794
  %m_807 = mul i32 %nstage, 528
  %a_808 = add i32 %a_806, %m_807
  %a_809 = add i32 %a_808, 0
  %xp_810 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_809
  store i16 %xs_789, ptr addrspace(3) %xp_810, align 2
  %xf_811 = bitcast i32 %vb_496 to float
  %xh_812 = fptrunc float %xf_811 to half
  %xi_813 = bitcast half %xh_812 to i16
  %xe_814 = and i16 %xi_813, 31744
  %xb_815 = icmp eq i16 %xe_814, 31744
  %z_816 = zext i32 %a_481 to i64
  %k_817 = add i64 %bzm, %z_816
  %k_818 = mul i64 %k_817, %n64
  %k_819 = trunc i64 %k_818 to i32
  %fl_820 = icmp ult i32 %k_819, %fk_788
  %fm_821 = select i1 %fl_820, i32 %k_819, i32 %fk_788
  %fk_822 = select i1 %xb_815, i32 %fm_821, i32 %fk_788
  %xs_823 = select i1 %xb_815, i16 0, i16 %xi_813
  %r_824 = lshr i32 %n_480, 4
  %m_825 = mul i32 %r_824, 264
  %n_826 = and i32 %n_480, 15
  %r_827 = lshr i32 %n_826, 1
  %n_828 = and i32 %n_826, 1
  %r_829 = lshr i32 %r_479, 2
  %n_830 = and i32 %r_829, 7
  %n_831 = and i32 %n_830, 1
  %s_832 = shl i32 %n_831, 2
  %r_833 = lshr i32 %n_830, 1
  %sw_834 = or i32 %s_832, %r_833
  %sx_835 = xor i32 %r_827, %sw_834
  %m_836 = mul i32 %r_479, 8
  %a_837 = add i32 %m_825, %m_836
  %a_838 = add i32 %a_837, %sx_835
  %s_839 = shl i32 %a_838, 1
  %a_840 = add i32 %s_839, %n_828
  %m_841 = mul i32 %nstage, 528
  %a_842 = add i32 %a_840, %m_841
  %a_843 = add i32 %a_842, 0
  %xp_844 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_843
  store i16 %xs_823, ptr addrspace(3) %xp_844, align 2
  %xf_845 = bitcast i32 %vb_515 to float
  %xh_846 = fptrunc float %xf_845 to half
  %xi_847 = bitcast half %xh_846 to i16
  %xe_848 = and i16 %xi_847, 31744
  %xb_849 = icmp eq i16 %xe_848, 31744
  %z_850 = zext i32 %a_501 to i64
  %k_851 = add i64 %bzmn, %z_850
  %k_852 = trunc i64 %k_851 to i32
  %fl_853 = icmp ult i32 %k_852, %fk_822
  %fm_854 = select i1 %fl_853, i32 %k_852, i32 %fk_822
  %fk_855 = select i1 %xb_849, i32 %fm_854, i32 %fk_822
  %xs_856 = select i1 %xb_849, i16 0, i16 %xi_847
  %r_857 = lshr i32 %r_498, 4
  %m_858 = mul i32 %r_857, 264
  %n_859 = and i32 %r_498, 15
  %r_860 = lshr i32 %n_859, 1
  %n_861 = and i32 %n_859, 1
  %r_862 = lshr i32 %n_499, 2
  %n_863 = and i32 %r_862, 7
  %n_864 = and i32 %n_863, 1
  %s_865 = shl i32 %n_864, 2
  %r_866 = lshr i32 %n_863, 1
  %sw_867 = or i32 %s_865, %r_866
  %sx_868 = xor i32 %r_860, %sw_867
  %m_869 = mul i32 %n_499, 8
  %a_870 = add i32 %m_858, %m_869
  %a_871 = add i32 %a_870, %sx_868
  %s_872 = shl i32 %a_871, 1
  %a_873 = add i32 %s_872, %n_861
  %m_874 = mul i32 %nstage, 528
  %a_875 = add i32 %a_873, %m_874
  %a_876 = add i32 %a_875, 1056
  %xp_877 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_876
  store i16 %xs_856, ptr addrspace(3) %xp_877, align 2
  %xf_878 = bitcast i32 %vb_534 to float
  %xh_879 = fptrunc float %xf_878 to half
  %xi_880 = bitcast half %xh_879 to i16
  %xe_881 = and i16 %xi_880, 31744
  %xb_882 = icmp eq i16 %xe_881, 31744
  %z_883 = zext i32 %a_520 to i64
  %k_884 = add i64 %bzmn, %z_883
  %k_885 = trunc i64 %k_884 to i32
  %fl_886 = icmp ult i32 %k_885, %fk_855
  %fm_887 = select i1 %fl_886, i32 %k_885, i32 %fk_855
  %fk_888 = select i1 %xb_882, i32 %fm_887, i32 %fk_855
  %xs_889 = select i1 %xb_882, i16 0, i16 %xi_880
  %r_890 = lshr i32 %r_517, 4
  %m_891 = mul i32 %r_890, 264
  %n_892 = and i32 %r_517, 15
  %r_893 = lshr i32 %n_892, 1
  %n_894 = and i32 %n_892, 1
  %r_895 = lshr i32 %n_518, 2
  %n_896 = and i32 %r_895, 7
  %n_897 = and i32 %n_896, 1
  %s_898 = shl i32 %n_897, 2
  %r_899 = lshr i32 %n_896, 1
  %sw_900 = or i32 %s_898, %r_899
  %sx_901 = xor i32 %r_893, %sw_900
  %m_902 = mul i32 %n_518, 8
  %a_903 = add i32 %m_891, %m_902
  %a_904 = add i32 %a_903, %sx_901
  %s_905 = shl i32 %a_904, 1
  %a_906 = add i32 %s_905, %n_894
  %m_907 = mul i32 %nstage, 528
  %a_908 = add i32 %a_906, %m_907
  %a_909 = add i32 %a_908, 1056
  %xp_910 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_909
  store i16 %xs_889, ptr addrspace(3) %xp_910, align 2
  %xf_911 = bitcast i32 %vb_553 to float
  %xh_912 = fptrunc float %xf_911 to half
  %xi_913 = bitcast half %xh_912 to i16
  %xe_914 = and i16 %xi_913, 31744
  %xb_915 = icmp eq i16 %xe_914, 31744
  %z_916 = zext i32 %a_539 to i64
  %k_917 = add i64 %bzmn, %z_916
  %k_918 = trunc i64 %k_917 to i32
  %fl_919 = icmp ult i32 %k_918, %fk_888
  %fm_920 = select i1 %fl_919, i32 %k_918, i32 %fk_888
  %fk_921 = select i1 %xb_915, i32 %fm_920, i32 %fk_888
  %xs_922 = select i1 %xb_915, i16 0, i16 %xi_913
  %r_923 = lshr i32 %r_536, 4
  %m_924 = mul i32 %r_923, 264
  %n_925 = and i32 %r_536, 15
  %r_926 = lshr i32 %n_925, 1
  %n_927 = and i32 %n_925, 1
  %r_928 = lshr i32 %n_537, 2
  %n_929 = and i32 %r_928, 7
  %n_930 = and i32 %n_929, 1
  %s_931 = shl i32 %n_930, 2
  %r_932 = lshr i32 %n_929, 1
  %sw_933 = or i32 %s_931, %r_932
  %sx_934 = xor i32 %r_926, %sw_933
  %m_935 = mul i32 %n_537, 8
  %a_936 = add i32 %m_924, %m_935
  %a_937 = add i32 %a_936, %sx_934
  %s_938 = shl i32 %a_937, 1
  %a_939 = add i32 %s_938, %n_927
  %m_940 = mul i32 %nstage, 528
  %a_941 = add i32 %a_939, %m_940
  %a_942 = add i32 %a_941, 1056
  %xp_943 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_942
  store i16 %xs_922, ptr addrspace(3) %xp_943, align 2
  %xf_944 = bitcast i32 %vb_572 to float
  %xh_945 = fptrunc float %xf_944 to half
  %xi_946 = bitcast half %xh_945 to i16
  %xe_947 = and i16 %xi_946, 31744
  %xb_948 = icmp eq i16 %xe_947, 31744
  %z_949 = zext i32 %a_558 to i64
  %k_950 = add i64 %bzmn, %z_949
  %k_951 = trunc i64 %k_950 to i32
  %fl_952 = icmp ult i32 %k_951, %fk_921
  %fm_953 = select i1 %fl_952, i32 %k_951, i32 %fk_921
  %fk_954 = select i1 %xb_948, i32 %fm_953, i32 %fk_921
  %xs_955 = select i1 %xb_948, i16 0, i16 %xi_946
  %r_956 = lshr i32 %r_555, 4
  %m_957 = mul i32 %r_956, 264
  %n_958 = and i32 %r_555, 15
  %r_959 = lshr i32 %n_958, 1
  %n_960 = and i32 %n_958, 1
  %r_961 = lshr i32 %n_556, 2
  %n_962 = and i32 %r_961, 7
  %n_963 = and i32 %n_962, 1
  %s_964 = shl i32 %n_963, 2
  %r_965 = lshr i32 %n_962, 1
  %sw_966 = or i32 %s_964, %r_965
  %sx_967 = xor i32 %r_959, %sw_966
  %m_968 = mul i32 %n_556, 8
  %a_969 = add i32 %m_957, %m_968
  %a_970 = add i32 %a_969, %sx_967
  %s_971 = shl i32 %a_970, 1
  %a_972 = add i32 %s_971, %n_960
  %m_973 = mul i32 %nstage, 528
  %a_974 = add i32 %a_972, %m_973
  %a_975 = add i32 %a_974, 1056
  %xp_976 = getelementptr i16, ptr addrspace(3) @sh, i32 %a_975
  store i16 %xs_955, ptr addrspace(3) %xp_976, align 2
  br i1 %more, label %loop, label %after
after:
  %fkfinal = phi i32 [ -1, %entry ], [ %fk_954, %ldj_563 ]
  %af_977 = phi float [ 0.0, %entry ], [ %ma_694, %ldj_563 ]
  %af_978 = phi float [ 0.0, %entry ], [ %ma_695, %ldj_563 ]
  %af_979 = phi float [ 0.0, %entry ], [ %ma_696, %ldj_563 ]
  %af_980 = phi float [ 0.0, %entry ], [ %ma_697, %ldj_563 ]
  %af_981 = phi float [ 0.0, %entry ], [ %ma_705, %ldj_563 ]
  %af_982 = phi float [ 0.0, %entry ], [ %ma_706, %ldj_563 ]
  %af_983 = phi float [ 0.0, %entry ], [ %ma_707, %ldj_563 ]
  %af_984 = phi float [ 0.0, %entry ], [ %ma_708, %ldj_563 ]
  %a_985 = add i32 %wyoff, 0
  %a_986 = add i32 %a_985, %g
  %a_987 = add i32 %wxoff, 0
  %s_988 = shl i32 %t, 1
  %a_989 = add i32 %a_987, %s_988
  %a_990 = add i32 %rowbase, %a_986
  %a_991 = add i32 %colbase, %a_989
  %c_992 = icmp ult i32 %a_990, %p0
  %c_993 = icmp ult i32 %a_991, %p2
  %v_994 = and i1 %c_992, %c_993
  %ob_995 = bitcast float %af_977 to i32
  %fe_996 = and i32 %ob_995, 2139095040
  %fx_997 = icmp eq i32 %fe_996, 2139095040
  %bd_998 = and i1 %fx_997, %v_994
  %z_999 = zext i32 %a_990 to i64
  %z_1000 = zext i32 %a_991 to i64
  %k_1001 = add i64 %bzm, %z_999
  %k_1002 = mul i64 %k_1001, %n64
  %k_1003 = add i64 %k_1002, %z_1000
  %k_1004 = trunc i64 %k_1003 to i32
  %fl_1005 = icmp ult i32 %k_1004, %fkfinal
  %fm_1006 = select i1 %fl_1005, i32 %k_1004, i32 %fkfinal
  %fk_1007 = select i1 %bd_998, i32 %fm_1006, i32 %fkfinal
  br i1 %v_994, label %st_1008, label %sj_1009
st_1008:
  %op_1010 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1003
  store float %af_977, ptr addrspace(1) %op_1010, align 4
  br label %sj_1009
sj_1009:
  %a_1011 = add i32 %wyoff, 0
  %a_1012 = add i32 %a_1011, %g
  %a_1013 = add i32 %wxoff, 1
  %s_1014 = shl i32 %t, 1
  %a_1015 = add i32 %a_1013, %s_1014
  %a_1016 = add i32 %rowbase, %a_1012
  %a_1017 = add i32 %colbase, %a_1015
  %c_1018 = icmp ult i32 %a_1016, %p0
  %c_1019 = icmp ult i32 %a_1017, %p2
  %v_1020 = and i1 %c_1018, %c_1019
  %ob_1021 = bitcast float %af_978 to i32
  %fe_1022 = and i32 %ob_1021, 2139095040
  %fx_1023 = icmp eq i32 %fe_1022, 2139095040
  %bd_1024 = and i1 %fx_1023, %v_1020
  %z_1025 = zext i32 %a_1016 to i64
  %z_1026 = zext i32 %a_1017 to i64
  %k_1027 = add i64 %bzm, %z_1025
  %k_1028 = mul i64 %k_1027, %n64
  %k_1029 = add i64 %k_1028, %z_1026
  %k_1030 = trunc i64 %k_1029 to i32
  %fl_1031 = icmp ult i32 %k_1030, %fk_1007
  %fm_1032 = select i1 %fl_1031, i32 %k_1030, i32 %fk_1007
  %fk_1033 = select i1 %bd_1024, i32 %fm_1032, i32 %fk_1007
  br i1 %v_1020, label %st_1034, label %sj_1035
st_1034:
  %op_1036 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1029
  store float %af_978, ptr addrspace(1) %op_1036, align 4
  br label %sj_1035
sj_1035:
  %a_1037 = add i32 %wyoff, 8
  %a_1038 = add i32 %a_1037, %g
  %a_1039 = add i32 %wxoff, 0
  %s_1040 = shl i32 %t, 1
  %a_1041 = add i32 %a_1039, %s_1040
  %a_1042 = add i32 %rowbase, %a_1038
  %a_1043 = add i32 %colbase, %a_1041
  %c_1044 = icmp ult i32 %a_1042, %p0
  %c_1045 = icmp ult i32 %a_1043, %p2
  %v_1046 = and i1 %c_1044, %c_1045
  %ob_1047 = bitcast float %af_979 to i32
  %fe_1048 = and i32 %ob_1047, 2139095040
  %fx_1049 = icmp eq i32 %fe_1048, 2139095040
  %bd_1050 = and i1 %fx_1049, %v_1046
  %z_1051 = zext i32 %a_1042 to i64
  %z_1052 = zext i32 %a_1043 to i64
  %k_1053 = add i64 %bzm, %z_1051
  %k_1054 = mul i64 %k_1053, %n64
  %k_1055 = add i64 %k_1054, %z_1052
  %k_1056 = trunc i64 %k_1055 to i32
  %fl_1057 = icmp ult i32 %k_1056, %fk_1033
  %fm_1058 = select i1 %fl_1057, i32 %k_1056, i32 %fk_1033
  %fk_1059 = select i1 %bd_1050, i32 %fm_1058, i32 %fk_1033
  br i1 %v_1046, label %st_1060, label %sj_1061
st_1060:
  %op_1062 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1055
  store float %af_979, ptr addrspace(1) %op_1062, align 4
  br label %sj_1061
sj_1061:
  %a_1063 = add i32 %wyoff, 8
  %a_1064 = add i32 %a_1063, %g
  %a_1065 = add i32 %wxoff, 1
  %s_1066 = shl i32 %t, 1
  %a_1067 = add i32 %a_1065, %s_1066
  %a_1068 = add i32 %rowbase, %a_1064
  %a_1069 = add i32 %colbase, %a_1067
  %c_1070 = icmp ult i32 %a_1068, %p0
  %c_1071 = icmp ult i32 %a_1069, %p2
  %v_1072 = and i1 %c_1070, %c_1071
  %ob_1073 = bitcast float %af_980 to i32
  %fe_1074 = and i32 %ob_1073, 2139095040
  %fx_1075 = icmp eq i32 %fe_1074, 2139095040
  %bd_1076 = and i1 %fx_1075, %v_1072
  %z_1077 = zext i32 %a_1068 to i64
  %z_1078 = zext i32 %a_1069 to i64
  %k_1079 = add i64 %bzm, %z_1077
  %k_1080 = mul i64 %k_1079, %n64
  %k_1081 = add i64 %k_1080, %z_1078
  %k_1082 = trunc i64 %k_1081 to i32
  %fl_1083 = icmp ult i32 %k_1082, %fk_1059
  %fm_1084 = select i1 %fl_1083, i32 %k_1082, i32 %fk_1059
  %fk_1085 = select i1 %bd_1076, i32 %fm_1084, i32 %fk_1059
  br i1 %v_1072, label %st_1086, label %sj_1087
st_1086:
  %op_1088 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1081
  store float %af_980, ptr addrspace(1) %op_1088, align 4
  br label %sj_1087
sj_1087:
  %a_1089 = add i32 %wyoff, 0
  %a_1090 = add i32 %a_1089, %g
  %a_1091 = add i32 %wxoff, 8
  %s_1092 = shl i32 %t, 1
  %a_1093 = add i32 %a_1091, %s_1092
  %a_1094 = add i32 %rowbase, %a_1090
  %a_1095 = add i32 %colbase, %a_1093
  %c_1096 = icmp ult i32 %a_1094, %p0
  %c_1097 = icmp ult i32 %a_1095, %p2
  %v_1098 = and i1 %c_1096, %c_1097
  %ob_1099 = bitcast float %af_981 to i32
  %fe_1100 = and i32 %ob_1099, 2139095040
  %fx_1101 = icmp eq i32 %fe_1100, 2139095040
  %bd_1102 = and i1 %fx_1101, %v_1098
  %z_1103 = zext i32 %a_1094 to i64
  %z_1104 = zext i32 %a_1095 to i64
  %k_1105 = add i64 %bzm, %z_1103
  %k_1106 = mul i64 %k_1105, %n64
  %k_1107 = add i64 %k_1106, %z_1104
  %k_1108 = trunc i64 %k_1107 to i32
  %fl_1109 = icmp ult i32 %k_1108, %fk_1085
  %fm_1110 = select i1 %fl_1109, i32 %k_1108, i32 %fk_1085
  %fk_1111 = select i1 %bd_1102, i32 %fm_1110, i32 %fk_1085
  br i1 %v_1098, label %st_1112, label %sj_1113
st_1112:
  %op_1114 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1107
  store float %af_981, ptr addrspace(1) %op_1114, align 4
  br label %sj_1113
sj_1113:
  %a_1115 = add i32 %wyoff, 0
  %a_1116 = add i32 %a_1115, %g
  %a_1117 = add i32 %wxoff, 9
  %s_1118 = shl i32 %t, 1
  %a_1119 = add i32 %a_1117, %s_1118
  %a_1120 = add i32 %rowbase, %a_1116
  %a_1121 = add i32 %colbase, %a_1119
  %c_1122 = icmp ult i32 %a_1120, %p0
  %c_1123 = icmp ult i32 %a_1121, %p2
  %v_1124 = and i1 %c_1122, %c_1123
  %ob_1125 = bitcast float %af_982 to i32
  %fe_1126 = and i32 %ob_1125, 2139095040
  %fx_1127 = icmp eq i32 %fe_1126, 2139095040
  %bd_1128 = and i1 %fx_1127, %v_1124
  %z_1129 = zext i32 %a_1120 to i64
  %z_1130 = zext i32 %a_1121 to i64
  %k_1131 = add i64 %bzm, %z_1129
  %k_1132 = mul i64 %k_1131, %n64
  %k_1133 = add i64 %k_1132, %z_1130
  %k_1134 = trunc i64 %k_1133 to i32
  %fl_1135 = icmp ult i32 %k_1134, %fk_1111
  %fm_1136 = select i1 %fl_1135, i32 %k_1134, i32 %fk_1111
  %fk_1137 = select i1 %bd_1128, i32 %fm_1136, i32 %fk_1111
  br i1 %v_1124, label %st_1138, label %sj_1139
st_1138:
  %op_1140 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1133
  store float %af_982, ptr addrspace(1) %op_1140, align 4
  br label %sj_1139
sj_1139:
  %a_1141 = add i32 %wyoff, 8
  %a_1142 = add i32 %a_1141, %g
  %a_1143 = add i32 %wxoff, 8
  %s_1144 = shl i32 %t, 1
  %a_1145 = add i32 %a_1143, %s_1144
  %a_1146 = add i32 %rowbase, %a_1142
  %a_1147 = add i32 %colbase, %a_1145
  %c_1148 = icmp ult i32 %a_1146, %p0
  %c_1149 = icmp ult i32 %a_1147, %p2
  %v_1150 = and i1 %c_1148, %c_1149
  %ob_1151 = bitcast float %af_983 to i32
  %fe_1152 = and i32 %ob_1151, 2139095040
  %fx_1153 = icmp eq i32 %fe_1152, 2139095040
  %bd_1154 = and i1 %fx_1153, %v_1150
  %z_1155 = zext i32 %a_1146 to i64
  %z_1156 = zext i32 %a_1147 to i64
  %k_1157 = add i64 %bzm, %z_1155
  %k_1158 = mul i64 %k_1157, %n64
  %k_1159 = add i64 %k_1158, %z_1156
  %k_1160 = trunc i64 %k_1159 to i32
  %fl_1161 = icmp ult i32 %k_1160, %fk_1137
  %fm_1162 = select i1 %fl_1161, i32 %k_1160, i32 %fk_1137
  %fk_1163 = select i1 %bd_1154, i32 %fm_1162, i32 %fk_1137
  br i1 %v_1150, label %st_1164, label %sj_1165
st_1164:
  %op_1166 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1159
  store float %af_983, ptr addrspace(1) %op_1166, align 4
  br label %sj_1165
sj_1165:
  %a_1167 = add i32 %wyoff, 8
  %a_1168 = add i32 %a_1167, %g
  %a_1169 = add i32 %wxoff, 9
  %s_1170 = shl i32 %t, 1
  %a_1171 = add i32 %a_1169, %s_1170
  %a_1172 = add i32 %rowbase, %a_1168
  %a_1173 = add i32 %colbase, %a_1171
  %c_1174 = icmp ult i32 %a_1172, %p0
  %c_1175 = icmp ult i32 %a_1173, %p2
  %v_1176 = and i1 %c_1174, %c_1175
  %ob_1177 = bitcast float %af_984 to i32
  %fe_1178 = and i32 %ob_1177, 2139095040
  %fx_1179 = icmp eq i32 %fe_1178, 2139095040
  %bd_1180 = and i1 %fx_1179, %v_1176
  %z_1181 = zext i32 %a_1172 to i64
  %z_1182 = zext i32 %a_1173 to i64
  %k_1183 = add i64 %bzm, %z_1181
  %k_1184 = mul i64 %k_1183, %n64
  %k_1185 = add i64 %k_1184, %z_1182
  %k_1186 = trunc i64 %k_1185 to i32
  %fl_1187 = icmp ult i32 %k_1186, %fk_1163
  %fm_1188 = select i1 %fl_1187, i32 %k_1186, i32 %fk_1163
  %fk_1189 = select i1 %bd_1180, i32 %fm_1188, i32 %fk_1163
  br i1 %v_1176, label %st_1190, label %sj_1191
st_1190:
  %op_1192 = getelementptr float, ptr addrspace(1) %b2, i64 %k_1185
  store float %af_984, ptr addrspace(1) %op_1192, align 4
  br label %sj_1191
sj_1191:
  %need_1193 = icmp ne i32 %fk_1189, -1
  br i1 %need_1193, label %flt, label %done
flt:
  %fo = atomicrmw umin ptr addrspace(1) %fault, i32 %fk_1189 monotonic, align 4
  br label %done
done:
  ret void
}
