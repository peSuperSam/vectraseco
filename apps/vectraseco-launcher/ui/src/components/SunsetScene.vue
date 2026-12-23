<script setup lang="ts">
import { computed } from "vue";
import { sceneNow, tone } from "../composables/useGarage";

const LOOKS = {
  sunset: {
    sky0: "#3a1466", sky1: "#a2267f", sky2: "#ff5a6e", sky3: "#ffb35c", sea0: "#e8527a", sea1: "#6a2380",
    sun: "#ffd98a", sunSize: 118, sunHeight: 168, cloud: "#ff8f86", city: "#8a2a7e", glint: "#ffd79a", curb: "#ff8f6b",
    glass: "#ff8f7e", shine: "#ffc59b", rim: "#ffcf7d",
  },
  night: {
    sky0: "#0d0a2b", sky1: "#1d1650", sky2: "#3f2a80", sky3: "#7a4aa6", sea0: "#3a2c78", sea1: "#150f3a",
    sun: "#f1ecff", sunSize: 46, sunHeight: 74, cloud: "#5a479c", city: "#241a55", glint: "#c9c2ff", curb: "#6a57b8",
    glass: "#8f86e0", shine: "#b9b0ff", rim: "#c9c2ff",
  },
  dawn: {
    sky0: "#2b3a80", sky1: "#7a5fae", sky2: "#f08fa6", sky3: "#ffd9a8", sea0: "#e39ab4", sea1: "#4a4c94",
    sun: "#fff0c4", sunSize: 92, sunHeight: 168, cloud: "#ffd0c6", city: "#6d5a9c", glint: "#fff0d0", curb: "#ffb59a",
    glass: "#ffc4bc", shine: "#ffe0c0", rim: "#ffe7b8",
  },
} as const;
const look = computed(() => LOOKS[sceneNow.value]);
</script>

<template>
  <!-- Anchored bottom right: sky, sea and road run past the view box, so any window size is filled. -->
  <svg
    viewBox="0 0 980 352"
    preserveAspectRatio="xMaxYMax meet"
    aria-hidden="true"
    class="pointer-events-none absolute inset-0 size-full overflow-visible"
  >
    <defs><linearGradient id="scene-sky" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="252"><stop offset="0" :stop-color="look.sky0"/><stop offset=".38" :stop-color="look.sky1"/><stop offset=".7" :stop-color="look.sky2"/><stop offset="1" :stop-color="look.sky3"/></linearGradient>
    <linearGradient id="scene-sea" x1="0" y1="0" x2="0" y2="1"><stop offset="0" :stop-color="look.sea0"/><stop offset="1" :stop-color="look.sea1"/></linearGradient>
    <linearGradient id="scene-left" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="620" y2="0"><stop offset="0" stop-color="#220b3f" stop-opacity=".94"/><stop offset=".55" stop-color="#2c0f4e" stop-opacity=".72"/><stop offset="1" stop-color="#2c0f4e" stop-opacity="0"/></linearGradient></defs>
    <path d="M-3000 -2000H980V252H-3000z" fill="url(#scene-sky)"/>
    <circle cx="742" :cy="look.sunHeight" :r="look.sunSize" :fill="look.sun"/>
    <path d="M560 92c40-14 96-10 150 0c-54 8-104 10-150 0ZM770 62c48-14 108-8 170 2c-60 8-116 10-170-2ZM420 48c40-10 80-8 124 0c-44 7-84 8-124 0Z" :fill="look.cloud" opacity=".7"/>
    <g :fill="look.city"><path d="M392 250v-34h22v34z"/><path d="M416 250v-58h16v58z"/><path d="M434 250v-42h26v42z"/><path d="M462 250v-74h14v74z"/><path d="M478 250v-50h24v50z"/><path d="M504 250v-30h30v30z"/><path d="M536 250v-64h16v64z"/><path d="M554 250v-38h22v38z"/><path d="M806 250v-36h20v36z"/><path d="M828 250v-60h16v60z"/><path d="M846 250v-44h28v44z"/><path d="M876 250v-78h18v78z"/><path d="M896 250v-52h24v52z"/><path d="M922 250v-34h30v34z"/><path d="M954 250v-58h26v58z"/></g>
    <path d="M-3000 250H980v54H-3000z" fill="url(#scene-sea)"/><path d="M646 258h192" :stroke="look.glint" stroke-width="3" stroke-linecap="round" opacity="0.9"/><path d="M672 267h140" :stroke="look.glint" stroke-width="3" stroke-linecap="round" opacity="0.75"/><path d="M658 276h168" :stroke="look.glint" stroke-width="3" stroke-linecap="round" opacity="0.6"/><path d="M698 285h88" :stroke="look.glint" stroke-width="3" stroke-linecap="round" opacity="0.55"/><path d="M684 294h116" :stroke="look.glint" stroke-width="3" stroke-linecap="round" opacity="0.4"/>
    <path d="M-3000 300H980v53H-3000z" fill="#2a1042"/><path d="M-3000 300H980v7H-3000z" :fill="look.curb"/>
    <path d="M430 334h70M548 334h70M900 334h70" stroke="#5b2f78" stroke-width="4"/>
    <g transform="translate(944 306) scale(1.2)" fill="#1e0a35"><path d="M-9 0C-4 -74 -14 -149 -37 -186L-30 -186C-2 -140 8 -74 9 0Z"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(-1 1) rotate(-12) scale(0.88)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(-1 1) rotate(-40) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(-1 1) rotate(-72) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(1 1) rotate(-78) scale(1.00)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(1 1) rotate(-48) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(1 1) rotate(-18) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-34 -186) scale(1 1) rotate(14) scale(0.88)"/></g>
    <g transform="translate(566 304) scale(0.8)" fill="#3a1360"><path d="M-9 0C-4 -70 -8 -141 -23 -176L-16 -176C4 -132 8 -70 9 0Z"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(-1 1) rotate(-12) scale(0.88)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(-1 1) rotate(-40) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(-1 1) rotate(-72) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(1 1) rotate(-78) scale(1.00)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(1 1) rotate(-48) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(1 1) rotate(-18) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(-20 -176) scale(1 1) rotate(14) scale(0.88)"/></g>
    <g transform="translate(470 304) scale(0.62)" fill="#4a1a68"><path d="M-9 0C-4 -76 10 -152 23 -190L30 -190C22 -142 8 -76 9 0Z"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(-1 1) rotate(-12) scale(0.88)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(-1 1) rotate(-40) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(-1 1) rotate(-72) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(1 1) rotate(-78) scale(1.00)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(1 1) rotate(-48) scale(0.96)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(1 1) rotate(-18) scale(0.92)"/><path d="M0 0C14 -30 62 -38 100 6C66 -10 26 -8 0 0Z" transform="translate(26 -190) scale(1 1) rotate(14) scale(0.88)"/></g>
    <path d="M-3000 -2000H620V353H-3000z" fill="url(#scene-left)"/>
    <g transform="translate(534 124) scale(.31)"><path d="M-90 640L1300 500C1400 560 1340 660 1040 722C740 776 120 770 -70 712C-110 696 -110 660 -90 640Z" fill="#12051f" opacity=".6"/>
    <path d="M-20 630C-14 690 30 712 90 706L210 676L300 660Z" fill="#160924"/><path d="M620 640L1190 520L1190 560L800 664Z" fill="#160924"/>
    <path d="M-32 362C60 314 170 290 252 266L300 230L455 108C480 92 530 80 600 72C700 58 860 57 1000 74C1070 83 1112 94 1150 120C1190 150 1214 188 1240 218C1272 224 1300 238 1306 264C1316 300 1316 332 1328 366C1331 402 1327 440 1318 470L1284 500L1184 544L815 634L625 660L620 676C560 690 420 686 300 672C180 662 60 648 -34 630C-52 622 -58 600 -58 560L-56 470C-56 420 -52 384 -32 362Z" :fill="tone(0.8)" stroke="#1b0c30" stroke-width="12" stroke-linejoin="round"/>
    <path d="M500 408C570 346 690 306 805 297L850 292L1064 272L1222 246C1250 220 1298 238 1304 264C1314 300 1314 332 1326 366C1329 402 1325 440 1316 468L1284 498L1184 542L815 632L660 520L668 480L592 478L598 440C592 420 560 408 500 408Z" :fill="tone(0.5)"/>
    <path d="M1068 274L1222 248C1250 224 1296 240 1302 266L1312 330L1204 372L832 440C850 400 856 350 850 300Z" :fill="tone(0.7)"/>
    <path d="M836 470L1206 398C1192 430 1186 470 1184 512L820 600C832 560 838 510 836 470Z" :fill="tone(0)"/>
    <path d="M820 600L1184 512L1184 542L815 632Z" :fill="tone(0.4)"/>
    <path d="M1262 370L1312 350L1326 366C1329 402 1325 440 1316 468L1284 498C1290 440 1282 396 1262 370Z" :fill="tone(0.2)"/>
    <path d="M600 480L668 480C640 520 632 590 625 658L618 672C500 690 380 680 300 670C180 660 60 646 -32 628C-50 620 -56 600 -56 582L360 600L520 590C570 570 592 530 600 480Z" :fill="tone(0.42)"/>
    <path d="M-32 364C60 316 170 292 266 266L796 274C802 286 802 292 796 297C690 304 570 346 500 408L0 404L-48 396C-44 382 -40 372 -32 364Z" :fill="tone(1)"/>
    <path d="M330 406C400 356 560 306 796 290L796 297C690 304 570 346 500 408Z" :fill="tone(0.68)"/>
    <path d="M120 318C200 292 250 282 300 276L560 280C420 296 300 330 220 380C180 370 130 350 120 318Z" :fill="look.shine" opacity=".55"/>
    <path d="M470 104C560 74 860 50 1000 76C1060 84 1100 92 1130 110C1060 98 1000 96 960 90L884 96C740 88 590 88 470 104Z" :fill="tone(1)"/>
    <path d="M284 264L455 106C600 90 760 90 872 98L810 272Z" fill="#38205a" stroke="#1b0c30" stroke-width="12" stroke-linejoin="round"/>
    <path d="M610 244C600 200 610 168 650 166C692 166 706 200 700 246ZM760 256C752 210 764 172 800 170L836 172L812 262Z" fill="#26123f"/>
    <path d="M322 250L468 114L588 104L452 254Z" :fill="look.glass" opacity=".62"/><path d="M488 254L622 102L660 100L530 256Z" :fill="look.glass" opacity=".5"/>
    <path d="M592 122L672 122L670 148L598 150Z" fill="#26123f"/><path d="M560 262C640 240 740 238 806 256L804 270L560 268Z" fill="#1b0c30"/>
    <path d="M912 110C945 100 985 100 1010 104L1058 272L960 288L848 272C862 220 885 150 912 110Z" fill="#40266a" stroke="#1b0c30" stroke-width="9" stroke-linejoin="round"/>
    <path d="M1028 104C1070 104 1106 114 1122 126L1174 246L1074 268Z" fill="#40266a" stroke="#1b0c30" stroke-width="9" stroke-linejoin="round"/>
    <path d="M1126 128C1164 154 1200 200 1218 236L1184 246Z" fill="#2b1548" stroke="#1b0c30" stroke-width="9" stroke-linejoin="round"/>
    <path d="M918 124C945 114 975 112 996 114L1024 210L880 236C888 196 900 158 918 124Z" :fill="look.glass" opacity=".45"/><path d="M1044 116C1070 116 1096 122 1110 132L1140 204L1068 222Z" :fill="look.glass" opacity=".5"/>
    <path d="M1008 100L1030 102L1076 268L1056 274Z" fill="#1b0c30"/>
    <path d="M246 268C250 242 270 230 298 230L268 264Z" :fill="tone(1)" stroke="#1b0c30" stroke-width="8" stroke-linejoin="round"/>
    <path d="M812 274C850 264 880 246 915 242C956 242 976 266 972 291C935 302 870 302 806 296Z" :fill="tone(1)" stroke="#1b0c30" stroke-width="8" stroke-linejoin="round"/><path d="M822 292C880 298 936 296 968 286C964 298 900 306 822 296Z" :fill="tone(0.2)"/>
    <path d="M500 408C570 346 690 306 805 297M850 302C860 400 857 500 852 590M1062 274C1086 330 1086 430 1071 536M1206 252C1230 290 1232 336 1216 372" fill="none" stroke="#5b4579" stroke-width="5"/>
    <path d="M592 478L668 478" stroke="#5b4579" stroke-width="5"/>
    <path d="M828 446L1205 380L1208 398L834 470C820 466 820 450 828 446Z" fill="#1b0c30"/><ellipse cx="847" cy="457" rx="12" ry="7" fill="#ff9a4a"/>
    <path d="M1040 324C1052 318 1066 318 1072 324L1072 352C1060 360 1046 360 1038 354ZM1186 298C1196 292 1206 292 1212 298L1212 324C1202 332 1190 332 1184 326Z" :fill="tone(1)" stroke="#5b4579" stroke-width="5"/><path d="M1042 338L1070 334M1188 312L1210 308" stroke="#5b4579" stroke-width="7"/>
    <path d="M1296 244C1310 280 1315 320 1313 346L1300 350C1300 312 1298 280 1290 250Z" fill="#ff2f55"/>
    <path d="M14 408L318 424L248 490L46 482C26 462 16 440 14 408Z" fill="#fff8f2" stroke="#1b0c30" stroke-width="6" stroke-linejoin="round"/><path d="M34 418L298 432L240 477L54 469C42 452 36 436 34 418Z" fill="#1b0c30"/><path d="M44 428L284 440" stroke="#5b4579" stroke-width="4"/><path d="M47 440L269 450" stroke="#5b4579" stroke-width="4"/><path d="M50 452L254 460" stroke="#5b4579" stroke-width="4"/><path d="M53 464L239 470" stroke="#5b4579" stroke-width="4"/>
    <ellipse cx="137" cy="448" rx="24" ry="25" fill="#1b0c30" stroke="#f3eaf6" stroke-width="7"/>
    <path d="M-55 460L20 468C70 494 190 496 262 482L588 482C582 512 566 526 540 526L100 522L-57 508Z" fill="#2b1840"/><path d="M-54 466L20 474C70 500 190 502 262 488L586 488" fill="none" stroke="#5b4579" stroke-width="5"/>
    <path d="M282 476C308 440 342 414 384 411L556 411C590 414 602 432 597 456L586 480Z" fill="#ffe7a6" stroke="#1b0c30" stroke-width="9" stroke-linejoin="round"/><path d="M496 414L556 414C586 417 598 432 593 456L584 476L478 476Z" fill="#f0d9d2"/><ellipse cx="549" cy="447" rx="24" ry="23" fill="#ff9a4a"/><ellipse cx="376" cy="449" rx="37" ry="26" fill="#fffbe8"/><ellipse cx="444" cy="446" rx="34" ry="28" fill="#fffbe8"/><path d="M496 414L478 476" stroke="#1b0c30" stroke-width="5"/>
    <path d="M-49 400L2 405C10 424 12 446 10 464L-55 457C-55 436 -53 416 -49 400Z" fill="#ffe7a6" stroke="#1b0c30" stroke-width="7"/>
    <path d="M36 516L204 522L202 590L38 580Z" fill="#fff8f2" stroke="#1b0c30" stroke-width="6" stroke-linejoin="round"/><path d="M39 519L201 525L201 538L39 532Z" fill="#3b56c4"/><text x="122" y="579" transform="rotate(2 122 579)" text-anchor="middle" font-family="Anton, sans-serif" font-size="39" letter-spacing="3" fill="#1b0c30">VSECO</text>
    <path d="M-57 570L330 594C388 598 394 644 348 642L-40 620C-52 612 -57 596 -57 570Z" fill="#1b0c30"/><path d="M-50 586L368 606" stroke="#4a3568" stroke-width="4"/><path d="M-50 598L368 617" stroke="#4a3568" stroke-width="4"/><path d="M-50 610L368 628" stroke="#4a3568" stroke-width="4"/>
    <path d="M428 596L492 598C520 602 520 640 488 641L432 640C408 636 406 602 428 596Z" fill="#1b0c30"/><ellipse cx="464" cy="618" rx="18" ry="17" fill="#cbbad9"/><ellipse cx="460" cy="613" rx="7" ry="6" fill="#ffffff"/>
    <path d="M620 676C630 540 676 426 746 426C806 428 836 510 824 604L812 640L700 730Z" fill="#12051f"/><path d="M640 596C654 480 700 412 752 412C800 414 838 470 842 540" fill="none" :stroke="tone(1)" stroke-width="13"/>
    <ellipse cx="722" cy="590" rx="96" ry="140" fill="#21112f"/><ellipse cx="734" cy="596" rx="78" ry="124" fill="#2f1b42"/><ellipse cx="738" cy="600" rx="60" ry="106" fill="#4d3a68"/><path d="M736 614L788 651L795 608L740 586Z" fill="#e6dbee"/><path d="M730 603L738 701L763 691L746 597Z" fill="#e6dbee"/><path d="M732 589L688 650L706 684L744 611Z" fill="#e6dbee"/><path d="M740 586L688 549L681 592L736 614Z" fill="#e6dbee"/><path d="M746 597L738 499L713 509L730 603Z" fill="#e6dbee"/><path d="M744 611L788 550L770 516L732 589Z" fill="#e6dbee"/><ellipse cx="738" cy="600" rx="60" ry="106" fill="none" stroke="#f3eaf6" stroke-width="9"/><ellipse cx="738" cy="600" rx="16" ry="25" fill="#cbbad9"/><ellipse cx="738" cy="600" rx="7" ry="12" fill="#4d3a68"/>
    <path d="M1184 546C1182 450 1204 374 1240 370C1268 374 1292 430 1284 502L1262 580Z" fill="#12051f"/><path d="M1190 470C1198 400 1222 356 1246 356C1264 358 1284 384 1292 420" fill="none" :stroke="tone(1)" stroke-width="10"/>
    <ellipse cx="1216" cy="500" rx="70" ry="112" fill="#21112f"/><ellipse cx="1234" cy="500" rx="48" ry="98" fill="#2f1b42"/><ellipse cx="1240" cy="501" rx="33" ry="78" fill="#4d3a68"/><path d="M1239 511L1267 538L1271 507L1241 491Z" fill="#e6dbee"/><path d="M1236 503L1240 575L1254 568L1244 499Z" fill="#e6dbee"/><path d="M1237 493L1213 538L1222 562L1243 509Z" fill="#e6dbee"/><path d="M1241 491L1213 464L1209 495L1239 511Z" fill="#e6dbee"/><path d="M1244 499L1240 427L1226 434L1236 503Z" fill="#e6dbee"/><path d="M1243 509L1267 464L1258 440L1237 493Z" fill="#e6dbee"/><ellipse cx="1240" cy="501" rx="33" ry="78" fill="none" stroke="#f3eaf6" stroke-width="5"/><ellipse cx="1240" cy="501" rx="9" ry="19" fill="#cbbad9"/><ellipse cx="1240" cy="501" rx="4" ry="9" fill="#4d3a68"/>
    <path d="M462 100C490 84 540 74 604 67C700 53 862 51 1002 68C1072 77 1116 88 1154 115C1195 146 1219 184 1243 212C1276 218 1306 232 1312 262C1321 298 1322 330 1333 364" fill="none" :stroke="look.rim" stroke-width="11" stroke-linecap="round"/></g>
    
  </svg>
</template>
